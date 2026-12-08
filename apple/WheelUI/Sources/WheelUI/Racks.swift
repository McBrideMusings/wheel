import SwiftUI
#if canImport(UIKit)
import UIKit
#else
import AppKit
#endif

/// The Racks style's design tokens (docs/racks-redesign/HANDOFF.md §3): every colour, type role,
/// spacing and radius a Racks view draws with. Views name a token, never a raw value.
public enum Racks {
    /// A colour token: its name in HANDOFF.md §3 and its sRGB value.
    public enum Tone: String, CaseIterable, Sendable {
        case bgList = "bg.list", bgPane = "bg.pane", bgOverview = "bg.overview"
        case surfaceCard = "surface.card", surfaceControl = "surface.control", surfaceBar = "surface.bar"
        case surfaceRaised = "surface.raised", surfaceSelected = "surface.selected"
        case surfaceSheet = "surface.sheet", surfaceCode = "surface.code", surfaceOutput = "surface.output"
        case lineHairline = "line.hairline", lineDivider = "line.divider", lineSeparator = "line.separator"
        case textPrimary = "text.primary", textSecondary = "text.secondary"
        case textTertiary = "text.tertiary", textCode = "text.code", textOnAccent = "text.onAccent"
        case accent = "accent", selectNavy = "select.navy"
        case codeChipText = "codeChip.text", codeChipBg = "codeChip.bg", codeChipBorder = "codeChip.border"
        case needsYou = "status.needsYou", working = "status.working", done = "status.done"
        case stopped = "status.stopped", endVoice = "status.endVoice", permissionBorder = "permission.border"
        case syntaxKeyword = "syntax.keyword", syntaxType = "syntax.type", syntaxString = "syntax.string"
        case syntaxComment = "syntax.comment", syntaxNumber = "syntax.number", syntaxProperty = "syntax.property"

        public var hex: UInt32 {
            switch self {
            case .bgList: 0x0A0D12
            case .bgPane: 0x0E111A
            case .bgOverview: 0x000000
            case .surfaceCard: 0x1E2025
            case .surfaceControl: 0x1A1D23
            case .surfaceBar: 0x16191E
            case .surfaceRaised: 0x2A2D33
            case .surfaceSelected: 0x2E3138
            case .surfaceSheet: 0x14171D
            case .surfaceCode: 0x151820
            case .surfaceOutput: 0x0B0D12
            case .lineHairline: 0x23262C
            case .lineDivider: 0x2E3137
            case .lineSeparator: 0x181B21
            case .textPrimary: 0xF2F3F5
            case .textSecondary: 0x8E9199
            case .textTertiary: 0x6E727A
            case .textCode: 0xC9CCD1
            case .textOnAccent: 0xFFFFFF
            case .accent, .working: 0x3B82F6
            case .selectNavy: 0x1B2B47
            case .codeChipText: 0x7FB2FF
            case .codeChipBg: 0x16203A
            case .codeChipBorder: 0x233258
            case .needsYou: 0xFF9F0A
            case .done: 0x4ADE80
            case .stopped: 0xFF6961
            case .endVoice: 0xEF5350
            case .permissionBorder: 0x4A3412
            case .syntaxKeyword: 0xFC5FA3
            case .syntaxType: 0x5DD8FF
            case .syntaxString: 0xFC6A5D
            case .syntaxComment: 0x6C7986
            case .syntaxNumber: 0xD0BF69
            case .syntaxProperty: 0xA167E6
            }
        }

        public var color: Color { Color(hex: hex) }
    }

    /// The floating pane pill's fill over full-screen pages: surface.control at 88% (HANDOFF.md §4.1).
    public static let floatingControl = Tone.surfaceControl.color.opacity(0.88)

    /// A type role from HANDOFF.md §3: its size at the Large Dynamic Type default, its weight,
    /// whether it is SF Mono, and the text style it scales with.
    public enum TypeRole: String, CaseIterable, Sendable {
        case hostName, headerTitle, headerSubtitle, chatBody, rowTitle, sectionHeader, toolRow
        case caption, monoInline, terminal, toolOutput, sheetTitle, sheetDescription, treeRow, segment

        public var size: CGFloat {
            switch self {
            case .hostName: 19
            case .headerTitle: 14
            case .headerSubtitle: 12
            case .chatBody, .rowTitle: 17
            case .sectionHeader: 15
            case .toolRow: 16
            case .caption: 13
            case .monoInline: 13
            case .terminal: 12.5
            case .toolOutput: 12
            case .sheetTitle, .sheetDescription: 18
            case .treeRow: 15
            case .segment: 14
            }
        }

        public var weight: Font.Weight {
            switch self {
            case .hostName, .headerTitle, .sectionHeader, .sheetTitle: .semibold
            default: .regular
            }
        }

        public var mono: Bool {
            switch self {
            case .monoInline, .terminal, .toolOutput: true
            default: false
            }
        }

        /// Line height at Large, where the handoff names one.
        public var lineHeight: CGFloat? {
        switch self {
        case .chatBody: 26
        case .sheetDescription: 25
        default: nil
        }
    }

        public var textStyle: Font.TextStyle {
            switch self {
            case .hostName, .sheetTitle: .title3
            case .headerTitle, .sectionHeader, .treeRow, .segment: .subheadline
            case .headerSubtitle, .caption: .caption
            case .chatBody, .rowTitle, .sheetDescription: .body
            case .toolRow: .callout
            case .monoInline, .terminal, .toolOutput: .footnote
            }
        }

        /// The size at a Dynamic Type setting: `size` at Large, scaled as the role's text style scales.
        /// macOS has no Dynamic Type, so there it is always `size`.
        public func size(at dynamicType: DynamicTypeSize) -> CGFloat {
            #if canImport(UIKit)
            if dynamicType == .large { return size }
            // UIFontMetrics rounds a fractional size even at Large (12.5 comes back 12.67), so scale by
            // the ratio to its own Large value, which keeps Large exact.
            let metrics = UIFontMetrics(forTextStyle: UIFont.TextStyle(textStyle))
            func scaled(_ category: UIContentSizeCategory) -> CGFloat {
                metrics.scaledValue(for: size, compatibleWith: UITraitCollection(preferredContentSizeCategory: category))
            }
            return size * scaled(UIContentSizeCategory(dynamicType)) / scaled(.large)
            #else
            return size
            #endif
        }

        /// The `lineSpacing` that puts lines `lineHeight` apart (scaled with the size): SwiftUI adds
        /// it to the font's own line height, which for SF Pro is larger than the point size.
        public func lineSpacing(at dynamicType: DynamicTypeSize) -> CGFloat {
            guard let lineHeight else { return 0 }
            let points = size(at: dynamicType)
            #if canImport(UIKit)
            let natural = UIFont.systemFont(ofSize: points, weight: weight.uiFont).lineHeight
            #else
            let natural = NSLayoutManager().defaultLineHeight(for: NSFont.systemFont(ofSize: points, weight: weight.nsFont))
            #endif
            return max(0, lineHeight * points / size - natural)
        }

        public func font(at dynamicType: DynamicTypeSize) -> Font {
            .system(size: size(at: dynamicType), weight: weight, design: mono ? .monospaced : .default)
        }
    }

    /// Spacing from HANDOFF.md §3.
    public enum Space {
        public static let listSide: CGFloat = 16
        public static let chatSide: CGFloat = 20
        public static let bottomSide: CGFloat = 12
        public static let cardPadding: CGFloat = 14
        public static let gapSmall: CGFloat = 8
        public static let gap: CGFloat = 10
        public static let gapLarge: CGFloat = 12
        public static let homeRow: CGFloat = 52
        public static let toolRow: CGFloat = 36
        public static let treeRow: CGFloat = 40
        public static let tile: CGFloat = 34
        public static let hitTarget: CGFloat = 44
    }

    /// The phone's browser toolbar, floating over the page.
    public enum Browser {
        public static let bar: CGFloat = 48
        public static let button: CGFloat = 40
        public static let gap: CGFloat = 8
        public static let side: CGFloat = 12
        public static let icon: CGFloat = 18
        public static let address: CGFloat = 15
        /// The small address label the bars shrink to, and how far it sits from the bottom.
        public static let label: CGFloat = 30
        public static let labelBottom: CGFloat = 18
        public static let labelText: CGFloat = 13
        /// The dark fade under the status bar, past the bar itself.
        public static let fade: CGFloat = 24
        public static let fadeOpacity = 0.55
    }

    /// The pane pill's sizes (HANDOFF.md §4.1, docs/racks-redesign/ios-mockups/PanePill.dc.html).
    public enum Pill {
        public static let height: CGFloat = 36
        public static let itemWidth: CGFloat = 40
        public static let itemHeight: CGFloat = 28
        public static let itemGap: CGFloat = 2
        public static let inset: CGFloat = 3
        /// Between the capsule and the round + to its right.
        public static let plusGap: CGFloat = 8
        public static let dot: CGFloat = 6
        public static let dotRight: CGFloat = 7
        public static let dotTop: CGFloat = 4
        /// From the pill's bottom edge to the bottom of the screen.
        public static let bottom: CGFloat = 30
        /// Above the pill, between it and the page.
        public static let top: CGFloat = 8
        public static let letters: CGFloat = 10
        public static let terminal: CGFloat = 11
        public static let symbol: CGFloat = 14
        public static let plus: CGFloat = 14
        public static let shadowRadius: CGFloat = 12
        public static let shadowY: CGFloat = 8
        public static let shadowOpacity: Double = 0.35
    }

    /// The agent chat's sizes (HANDOFF.md §4.2 and §4.4–§4.7, docs/racks-redesign/ios-mockups/R-Chat.dc.html).
    public enum Chat {
        /// The header's back button, title pill and right pill.
        public static let headerControl: CGFloat = 44
        public static let headerSide: CGFloat = 14
        /// A control inside the right pill: the ring's and the •••'s tap areas.
        public static let headerInner: CGFloat = 38
        public static let headerInnerWidth: CGFloat = 40
        public static let headerPillLeading: CGFloat = 4
        public static let headerPillTrailing: CGFloat = 2
        /// The back chevron, the •••s and the composer's symbols.
        public static let backIcon: CGFloat = 17
        public static let moreIcon: CGFloat = 15
        public static let icon: CGFloat = 16
        public static let smallIcon: CGFloat = 14
        public static let hairline: CGFloat = 1
        public static let ring: CGFloat = 30
        public static let ringLine: CGFloat = 2.5
        public static let ringLabel: CGFloat = 10
        /// The composer's round buttons and model pill.
        public static let composerButton: CGFloat = 40
        public static let composerTop: CGFloat = 14
        public static let composerInset: CGFloat = 8
        public static let modelPillSide: CGFloat = 16
        public static let permissionDot: CGFloat = 8
        public static let commandRadius: CGFloat = 12
        public static let toolIcon: CGFloat = 20
        public static let statusLine: CGFloat = 30
        public static let statusDot: CGFloat = 5
        public static let statusDotGap: CGFloat = 4
        public static let modelPillGap: CGFloat = 6
    }

    /// A sheet's chrome and rows (HANDOFF.md §4.9, R10).
    /// The phone's Files pane tree and its filter (R-Files).
    public enum Files {
        public static let filterHeight: CGFloat = 36
        public static let filterInset: CGFloat = 3
        public static let filterTop: CGFloat = 12
        public static let filterBottom: CGFloat = 6
        public static let side: CGFloat = 8
        public static let top: CGFloat = 4
        public static let rowGap: CGFloat = 2
        public static let rowSide: CGFloat = 12
        public static let rowRadius: CGFloat = 12
        public static let indent: CGFloat = 18
        public static let chevron: CGFloat = 12
        public static let icon: CGFloat = 16
    }

    public enum Sheet {
        public static let header: CGFloat = 64
        public static let headerTop: CGFloat = 8
        public static let close: CGFloat = 46
        public static let sectionTop: CGFloat = 18
        public static let sectionSide: CGFloat = 24
        public static let rowRadius: CGFloat = 22
        public static let glyph: CGFloat = 20
        public static let glyphTop: CGFloat = 2
        public static let lineGap: CGFloat = 4
        public static let stop: CGFloat = 36
        public static let stopLine: CGFloat = 2
        public static let stopSquare: CGFloat = 10
        public static let stopSquareRadius: CGFloat = 2
        /// R11's tool sheet (docs/racks-redesign/ios-mockups/R-Tool.dc.html): the status badge, the
        /// command and output blocks, their copy buttons and the Rerun capsule.
        public static let badgeRadius: CGFloat = 10
        public static let badgeVertical: CGFloat = 3
        public static let badgeSide: CGFloat = 9
        public static let badgeFill: Double = 0.2
        public static let descriptionLine: CGFloat = 25
        public static let blockRadius: CGFloat = 20
        public static let blockVertical: CGFloat = 14
        public static let blockSide: CGFloat = 16
        public static let copy: CGFloat = 40
        public static let labelTop: CGFloat = 6
        public static let action: CGFloat = 46
        /// The most output the sheet draws; copy takes all of it.
        public static let outputShown = 20_000
    }

    /// Corner radii from HANDOFF.md §3; capsules and round buttons use height / 2.
    public enum Radius {
        public static let rowCard: CGFloat = 26
        public static let composer: CGFloat = 26
        public static let permissionCard: CGFloat = 24
        public static let sheet: CGFloat = 34
        public static let previewCard: CGFloat = 20
        public static let chip: CGFloat = 16
        public static let tile: CGFloat = 9
    }
}

/// Sets a Racks type role's font, following the view's Dynamic Type setting.
struct RacksFont: ViewModifier {
    let role: Racks.TypeRole
    @Environment(\.dynamicTypeSize) private var dynamicType

    func body(content: Content) -> some View {
        content.font(role.font(at: dynamicType)).lineSpacing(role.lineSpacing(at: dynamicType))
    }
}

public extension View {
    func racksFont(_ role: Racks.TypeRole) -> some View { modifier(RacksFont(role: role)) }
}

#if canImport(UIKit)
private extension UIContentSizeCategory {
    init(_ size: DynamicTypeSize) {
        switch size {
        case .xSmall: self = .extraSmall
        case .small: self = .small
        case .medium: self = .medium
        case .large: self = .large
        case .xLarge: self = .extraLarge
        case .xxLarge: self = .extraExtraLarge
        case .xxxLarge: self = .extraExtraExtraLarge
        case .accessibility1: self = .accessibilityMedium
        case .accessibility2: self = .accessibilityLarge
        case .accessibility3: self = .accessibilityExtraLarge
        case .accessibility4: self = .accessibilityExtraExtraLarge
        case .accessibility5: self = .accessibilityExtraExtraExtraLarge
        @unknown default: self = .large
        }
    }
}

private extension UIFont.TextStyle {
    init(_ style: Font.TextStyle) {
        switch style {
        case .largeTitle: self = .largeTitle
        case .title: self = .title1
        case .title2: self = .title2
        case .title3: self = .title3
        case .headline: self = .headline
        case .subheadline: self = .subheadline
        case .callout: self = .callout
        case .footnote: self = .footnote
        case .caption: self = .caption1
        case .caption2: self = .caption2
        default: self = .body
        }
    }
}
#endif

private extension Font.Weight {
    #if canImport(UIKit)
    var uiFont: UIFont.Weight { self == .semibold ? .semibold : .regular }
    #else
    var nsFont: NSFont.Weight { self == .semibold ? .semibold : .regular }
    #endif
}
