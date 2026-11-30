import SwiftUI
import WheelKit
import WheelUI

/// A card an agent put in its transcript (`wheel agent card`), drawn live from what the phone holds: a pane card is one
/// line naming the pane, its space and status, over the last line of an agent's latest reply, and opens the pane (the
/// request that agent waits on shows above the composer); an artifact card is a link that opens the artifact's page in a
/// sheet.
struct ChatCard: View {
    let model: PhoneModel
    let agent: String
    let card: CardRef

    var body: some View {
        switch card {
        case let .pane(pane):
            PaneCard(model: model, agent: agent, pane: pane)
        case let .artifact(id, artifact, space):
            ArtifactCard(model: model, agent: agent, id: id, artifact: artifact, space: space)
        case .unknown:
            CardFrame {
                Text("A card this version of Wheel does not draw.").font(ChatFont.line).foregroundStyle(.secondary)
            }
        }
    }

    static var cards: (PhoneModel) -> ChatCards {
        { model in ChatCards { card, chat in AnyView(ChatCard(model: model, agent: chat.name, card: card)) } }
    }

    /// An ```agents line's pane as the phone holds it: what it waits on or does now, and opening it.
    static func agentRows(_ model: PhoneModel) -> ChatAgentRows {
        ChatAgentRows(
            state: { pane in
                guard let space = model.spaces.first(where: { $0.allPanes.contains { $0.id == pane } }),
                      let info = space.allPanes.first(where: { $0.id == pane }) else { return nil }
                if case let .agent(agent, _, _) = info.kind, let perm = model.perms.first(where: { $0.agent == agent }) {
                    return perm.isQuestion ? .asks : .wantsToRun
                }
                switch space.paneStatuses[pane] {
                case .needsYou?: return .asks
                case .stopped?: return .failed
                case .working?: return .working
                case .done?, .idle?, nil: return .idle
                }
            },
            open: { pane in
                guard let space = model.spaces.first(where: { $0.allPanes.contains { $0.id == pane } }) else { return }
                Log.info("agents row: open pane \(pane)")
                model.focus(space: space.id, pane: pane)
            }
        )
    }
}

private struct PaneCard: View {
    let model: PhoneModel
    let agent: String
    let pane: String

    /// The most lines of the agent's latest reply the card shows, as on the Mac.
    private static let replyLines = 1

    var body: some View {
        if let space = model.spaces.first(where: { $0.allPanes.contains { $0.id == pane } }),
           let info = space.allPanes.first(where: { $0.id == pane }) {
            card(space: space, kind: info.kind)
        } else {
            CardFrame {
                Text("Pane \(pane)").font(ChatFont.meta).foregroundStyle(.secondary)
                Text("This pane is closed.").font(ChatFont.line).foregroundStyle(.secondary)
            }
            .onAppear { Log.info("card in \(agent): pane \(pane) closed") }
        }
    }

    private func card(space: SpaceInfo, kind: PaneKind) -> some View {
        let status = space.paneStatuses[pane]
        let name = model.pageName(pane, in: space)
        let paneAgent: String? = if case let .agent(a, _, _) = kind { a } else { nil }
        let kindName: String = if case let .agent(_, harness, _) = kind { harness } else { kind.name }
        let perm = paneAgent.flatMap { a in model.perms.first { $0.agent == a } }
        let reply = paneAgent.flatMap { model.chats[$0] }.map { Self.latest($0.transcript) } ?? ""
        // What phone.log records of the card, logged each time it changes.
        let drawn = "pane \(pane) (\(kind.name), \(name), \(status?.label ?? "no status")) request \(perm?.id ?? "none") reply \(reply.split(separator: "\n").last ?? "none")"
        let body = perm?.title ?? (reply.isEmpty ? status?.label ?? "" : reply)
        return VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: Racks.Space.gapSmall) {
                Text(Self.mark(kind, kindName))
                    .racksFont(.monoInline)
                    .foregroundStyle(Racks.Tone.textSecondary.color)
                Text("\(name) · \(space.name)")
                    .racksFont(.caption)
                    .foregroundStyle(Racks.Tone.textSecondary.color)
                    .lineLimit(1)
                Spacer(minLength: Racks.Space.gapSmall)
                Button {
                    Log.info("card in \(agent): open pane \(pane)")
                    model.focus(space: space.id, pane: pane)
                } label: {
                    Text("Open ›").racksFont(.caption).foregroundStyle(Racks.Tone.textSecondary.color)
                        .frame(minHeight: Racks.Space.hitTarget)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityIdentifier("card open \(pane)")
            }
            .padding(.horizontal, Racks.Space.cardPadding)
            if !body.isEmpty {
                Rectangle().fill(Racks.Tone.lineHairline.color).frame(height: Racks.Chat.hairline)
                Text(body)
                    .racksFont(.toolRow)
                    .foregroundStyle(Racks.Tone.textPrimary.color)
                    .lineLimit(Self.replyLines + 2)
                    .fixedSize(horizontal: false, vertical: true)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(Racks.Space.cardPadding)
            }
        }
        .background(Racks.Tone.surfaceCode.color, in: RoundedRectangle(cornerRadius: Racks.Radius.previewCard, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: Racks.Radius.previewCard, style: .continuous)
            .strokeBorder(Racks.Tone.lineHairline.color, lineWidth: Racks.Chat.hairline))
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("pane card \(pane)")
        .onChange(of: drawn, initial: true) { _, drawn in Log.info("card in \(agent): \(drawn)") }
    }

    /// The pane's lettermark as the pane pill draws it ("CX"), or its kind's name.
    private static func mark(_ kind: PaneKind, _ name: String) -> String {
        if case let .letters(letters, _) = PillItem.glyph(kind, plugin: false, chat: false) { letters } else { name }
    }

    /// The last lines of the agent's latest reply in `transcript`, at most `replyLines` of them, as on the Mac.
    private static func latest(_ transcript: Transcript) -> String {
        let reply = transcript.rows.last { row in
            if case let .agent(text) = row.kind { !text.allSatisfy(\.isWhitespace) } else { false }
        }
        guard case let .agent(text)? = reply?.kind else { return "" }
        return SuggestionsFence.split(text).prose.split(separator: "\n", omittingEmptySubsequences: true).suffix(replyLines).joined(separator: "\n")
    }
}

private struct ArtifactCard: View {
    let model: PhoneModel
    let agent: String
    let id: String
    let artifact: ArtifactRef
    let space: String?
    @State private var open = false

    var body: some View {
        Button {
            Log.info("card in \(agent): open artifact \(artifact.name) page \(id)")
            open = true
        } label: {
            HStack(spacing: 6) {
                Image(systemName: "doc.richtext")
                Text(artifact.name).font(ChatFont.line).lineLimit(1)
                Text("artifact · \(artifact.scope.rawValue)").font(ChatFont.meta).foregroundStyle(.secondary).lineLimit(1)
                Spacer(minLength: 0)
            }
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .foregroundStyle(.tint)
        .padding(.vertical, 4)
        .accessibilityIdentifier("card link \(id)")
        .onAppear { Log.info("card in \(agent): artifact \(artifact.name) link page \(id)") }
        .sheet(isPresented: $open) {
            ArtifactSheet(model: model, id: id, artifact: artifact, space: space)
        }
    }
}

/// An artifact card's page, opened from its link: the whole sheet, until it is dismissed.
private struct ArtifactSheet: View {
    let model: PhoneModel
    let id: String
    let artifact: ArtifactRef
    let space: String?
    @State private var web: WebPane?
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        NavigationStack {
            Group {
                if let web { WebBody(web: web) } else { Color.clear }
            }
            .navigationTitle(artifact.name)
            .navigationBarTitleDisplayMode(.inline)
            .toolbar { ToolbarItem(placement: .confirmationAction) { Button("Done") { dismiss() } } }
        }
        .onAppear { web = model.cardPage(id, artifact: artifact, space: space) }
        .onDisappear {
            model.cardPageHidden(id)
            web = nil
        }
    }
}
