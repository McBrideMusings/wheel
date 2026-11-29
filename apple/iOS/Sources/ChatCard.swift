import SwiftUI
import WheelKit
import WheelUI

/// A card an agent put in its transcript (`wheel agent card`), drawn live from what the phone holds: a pane card names
/// the pane, its space and status, shows an agent's latest reply and the request it waits on (the request card the
/// agent's own pane draws), and opens the pane; an
/// artifact card holds the artifact's page.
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
}

private struct PaneCard: View {
    let model: PhoneModel
    let agent: String
    let pane: String

    /// The most lines of the agent's latest reply the card shows, as on the Mac.
    private static let replyLines = 4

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
        return CardFrame {
            HStack(spacing: 6) {
                StatusDot(status: status, shown: model.statusDots)
                VStack(alignment: .leading, spacing: 1) {
                    Text("\(kindName) · \(name)").font(ChatFont.line).lineLimit(1)
                    Text("\(space.name) · \(pane)").font(ChatFont.meta).foregroundStyle(.secondary).lineLimit(1)
                }
                Spacer(minLength: 8)
                Button("Open") {
                    Log.info("card in \(agent): open pane \(pane)")
                    model.focus(space: space.id, pane: pane)
                }
                .buttonStyle(.bordered)
                .controlSize(.small)
                .accessibilityIdentifier("card open \(pane)")
            }
            if !reply.isEmpty {
                Text(reply).font(ChatFont.line).foregroundStyle(.secondary).lineLimit(Self.replyLines)
            } else if let status {
                Text(status.label).font(ChatFont.meta).foregroundStyle(.secondary)
            }
            // The request card above a composer, whole: what a person reads before answering, and its thumb-safe buttons.
            if let perm {
                PermissionCard(perm: perm, count: 1, answer: { model.answer($0, $1) })
            }
        }
        .onChange(of: drawn, initial: true) { _, drawn in Log.info("card in \(agent): \(drawn)") }
    }

    /// The last lines of the agent's latest reply in `transcript`, at most `replyLines` of them, as on the Mac.
    private static func latest(_ transcript: Transcript) -> String {
        let reply = transcript.rows.last { row in
            if case let .agent(text) = row.kind { !text.allSatisfy(\.isWhitespace) } else { false }
        }
        guard case let .agent(text)? = reply?.kind else { return "" }
        return text.split(separator: "\n", omittingEmptySubsequences: true).suffix(replyLines).joined(separator: "\n")
    }
}

private struct ArtifactCard: View {
    let model: PhoneModel
    let agent: String
    let id: String
    let artifact: ArtifactRef
    let space: String?
    @State private var web: WebPane?

    /// The page's height in the column, as on the Mac.
    private static let pageHeight: CGFloat = 240

    var body: some View {
        CardFrame {
            Text("artifact · \(artifact.name) (\(artifact.scope.rawValue))").font(ChatFont.meta).foregroundStyle(.secondary)
            Group {
                if let web { WebBody(web: web) } else { Color.clear }
            }
            .frame(height: Self.pageHeight)
            .clipShape(RoundedRectangle(cornerRadius: 6))
        }
        .onAppear {
            web = model.cardPage(id, artifact: artifact, space: space)
            Log.info("card in \(agent): artifact \(artifact.name) page \(id)")
        }
        .onDisappear {
            model.cardPageHidden(id)
            web = nil
        }
    }
}
