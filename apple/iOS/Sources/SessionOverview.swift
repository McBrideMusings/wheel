import SwiftUI
import WheelKit
import WheelUI

/// One of the header pill's two icons.
struct HeaderPillIcon: View {
    let symbol: String

    var body: some View {
        Image(systemName: symbol).font(.system(size: Racks.Chat.moreIcon, weight: .semibold))
            .foregroundStyle(Racks.Tone.textPrimary.color)
            .frame(width: Racks.Chat.headerInnerWidth, height: Racks.Chat.headerInner)
            .contentShape(Rectangle())
    }
}

/// A page header's right pill: the button that opens the overview, then the page's ⋯.
struct HeaderPill<More: View>: View {
    /// Nil disables the button.
    let overview: (() -> Void)?
    @ViewBuilder let more: () -> More

    var body: some View {
        HStack(spacing: 0) {
            Button { overview?() } label: { HeaderPillIcon(symbol: "square.on.square") }
                .buttonStyle(.plain)
                .disabled(overview == nil)
                .accessibilityLabel("Overview")
                .accessibilityIdentifier("overview button")
            more()
        }
        .padding(.leading, Racks.Chat.headerPillLeading).padding(.trailing, Racks.Chat.headerPillTrailing)
        .frame(height: Racks.Chat.headerControl)
        .racksControl(Capsule())
    }
}

/// The shown session as a carousel: one page per space, one rect per pane of that space. A tap on a rect shows the pane.
struct SessionOverview: View {
    let model: PhoneModel
    let servers: ServerList
    let openSettings: () -> Void
    let close: () -> Void
    @State private var page: String?

    /// The size a pane is laid out at before it is shrunk into its rect.
    static let paneSize = CGSize(width: 390, height: 515)

    private var spaces: [SpaceInfo] {
        (model.shownSession?.spaces ?? []).compactMap { id in model.spaces.first { $0.id == id } }
    }

    private var space: SpaceInfo? { spaces.first { $0.id == page } ?? model.activeSpace }

    var body: some View {
        VStack(spacing: 0) {
            header
            TabView(selection: $page) {
                ForEach(spaces) { space in
                    grid(space).tag(Optional(space.id))
                }
            }
            .tabViewStyle(.page(indexDisplayMode: .never))
            footer
        }
        .background(Racks.Tone.bgOverview.color.ignoresSafeArea())
        .environment(\.colorScheme, .dark)
        .onAppear {
            page = model.activeSpace?.id
            Log.info("overview open: session \(model.shownSession?.name ?? "none"), \(spaces.count) spaces")
        }
        .onChange(of: page) { _, page in
            guard let space else { return }
            Log.info("overview page \(page ?? "none"): \(panes(space).count) panes")
        }
        .onChange(of: model.shownSession?.id) { _, _ in page = model.activeSpace?.id }
        .accessibilityElement(children: .contain)
        .accessibilityAddTraits(.isModal)
        .accessibilityIdentifier("overview")
    }

    private func panes(_ space: SpaceInfo) -> [(id: String, kind: PaneKind)] {
        space.root.readingOrder + space.popped.flatMap(\.readingOrder)
    }

    private var header: some View {
        let shown = space.flatMap { space in panes(space).first { $0.id == space.focus } ?? panes(space).first }
        return HStack(spacing: Racks.Space.gapSmall) {
            Button {
                Log.info("overview close")
                close()
            } label: {
                Image(systemName: "xmark").font(.system(size: Racks.Chat.backIcon, weight: .semibold))
                    .frame(width: Racks.Chat.headerControl, height: Racks.Chat.headerControl)
                    .racksControl(Circle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Close")
            .accessibilityIdentifier("overview close")
            if let shown { tile(shown.kind) }
            Menu {
                ForEach(model.sessions) { session in
                    Button(session.name) { model.selectSession(session.id) }
                }
            } label: {
                VStack(alignment: .leading, spacing: 0) {
                    Text(shown.flatMap { pane in space.map { model.pageName(pane.id, in: $0) } } ?? "No panes")
                        .racksFont(.headerTitle).foregroundStyle(Racks.Tone.textPrimary.color)
                    HStack(spacing: 4) {
                        Text(model.shownSession?.name ?? "")
                        Image(systemName: "chevron.down").imageScale(.small)
                    }
                    .racksFont(.headerSubtitle).foregroundStyle(Racks.Tone.textSecondary.color)
                }
                .lineLimit(1)
                .frame(minHeight: Racks.Chat.headerControl)
            }
            .accessibilityIdentifier("overview session")
            Spacer(minLength: 0)
            if let shown {
                PaneMenu(model: model, pane: shown.id, kind: shown.kind, openSettings: openSettings) {
                    EmptyView()
                } label: {
                    PageMore()
                }
            }
        }
        .padding(.horizontal, Racks.Chat.headerSide)
        .padding(.vertical, Racks.Space.gap)
        .overlay(alignment: .bottom) { Racks.Tone.lineSeparator.color.frame(height: Racks.Chat.hairline) }
    }

    /// A pane's desktop-style tile.
    private func tile(_ kind: PaneKind) -> some View {
        PaneTile(kind).image(size: 28).accessibilityHidden(true)
    }

    private func grid(_ space: SpaceInfo) -> some View {
        GeometryReader { geo in
            let gap: CGFloat = 12
            let side: CGFloat = 18
            let width = (geo.size.width - side * 2 - gap) / 2
            ScrollView {
                LazyVGrid(columns: [GridItem(.fixed(width), spacing: gap), GridItem(.fixed(width))], spacing: 20) {
                    ForEach(panes(space), id: \.id) { pane in
                        rect(pane, in: space, width: width)
                    }
                }
                .frame(maxWidth: .infinity, minHeight: geo.size.height)
            }
        }
    }

    private func rect(_ pane: (id: String, kind: PaneKind), in space: SpaceInfo, width: CGFloat) -> some View {
        let shown = pane.id == space.focus
        let inner = width - 10
        let scale = inner / Self.paneSize.width
        let needs = if case .needsYou = model.paneStatus(pane.id) { true } else { false }
        return VStack(alignment: .leading, spacing: 8) {
            preview(pane, in: space)
                .frame(width: Self.paneSize.width, height: Self.paneSize.height)
                .scaleEffect(scale)
                .frame(width: inner, height: Self.paneSize.height * scale)
                .background(Racks.Tone.bgPane.color)
                .clipShape(RoundedRectangle(cornerRadius: 22, style: .continuous))
                .allowsHitTesting(false)
                .padding(5)
                // The outline's room is kept on every rect, so choosing one moves nothing.
                .overlay {
                    RoundedRectangle(cornerRadius: 27, style: .continuous)
                        .strokeBorder(shown ? Racks.Tone.textPrimary.color : .clear, lineWidth: 3)
                }
            HStack(spacing: 6) {
                tile(pane.kind)
                Text(model.pageName(pane.id, in: space))
                    .racksFont(.headerSubtitle)
                    .foregroundStyle(shown ? Racks.Tone.textPrimary.color : Racks.Tone.textSecondary.color)
                    .lineLimit(1)
                Spacer(minLength: 0)
                Circle().fill(needs ? Racks.Tone.needsYou.color : .clear).frame(width: 7, height: 7)
            }
            .padding(.horizontal, 8)
        }
        .frame(width: width)
        .accessibilityHidden(true)
        // Over the preview, not around it: a terminal's UIKit view takes the touches of a button it sits inside.
        .overlay {
            Button {
                Log.info("overview tap \(pane.id) in \(space.id)")
                model.focus(space: space.id, pane: pane.id)
                close()
            } label: {
                Color.clear.contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel(model.pageName(pane.id, in: space))
            .accessibilityIdentifier("overview pane \(pane.id)")
        }
    }

    @ViewBuilder private func preview(_ pane: (id: String, kind: PaneKind), in space: SpaceInfo) -> some View {
        if case let .agent(agent, _, _) = pane.kind, let chat = model.chats[agent] {
            TranscriptPreview(chat: chat, empty: "Give this agent a task.", look: model.appearance(forAgent: chat.name))
        } else if case let .terminal(term, _) = pane.kind {
            TerminalEmbed(model: model, host: PhoneModel.previewHost + pane.id, term: term, keys: false).id(term)
        } else {
            VStack(spacing: 14) {
                PaneIcon(kind: pane.kind).scaleEffect(2.5)
                Text(model.pageName(pane.id, in: space)).font(.title2).foregroundStyle(Racks.Tone.textSecondary.color)
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        }
    }

    private var footer: some View {
        VStack(spacing: 14) {
            Menu {
                ForEach(servers.servers) { server in
                    Button(server.serverName) {
                        servers.show(server)
                        close()
                    }
                }
            } label: {
                HStack(spacing: 10) {
                    Image(systemName: "display")
                    Text(model.serverName).lineLimit(1)
                    Image(systemName: "chevron.up.chevron.down").imageScale(.small)
                }
                .racksFont(.headerTitle)
                .padding(.horizontal, 18)
                .frame(height: Racks.Chat.headerControl)
                .racksControl(Capsule())
            }
            .accessibilityIdentifier("overview server")
            Text(space?.name ?? "").font(.title3.weight(.semibold)).foregroundStyle(Racks.Tone.textPrimary.color).lineLimit(1)
            HStack(spacing: 10) {
                ForEach(spaces) { other in
                    Circle()
                        .fill(other.id == space?.id ? Racks.Tone.textPrimary.color : Racks.Tone.lineDivider.color)
                        .frame(width: 8, height: 8)
                }
            }
            .accessibilityElement()
            .accessibilityLabel("Space \((spaces.firstIndex { $0.id == space?.id } ?? 0) + 1) of \(spaces.count)")
        }
        .padding(.vertical, 12)
    }
}
