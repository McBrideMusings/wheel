import SwiftUI
import WheelKit
import WheelUI

/// One machine's agents as the carousel's second view: every agent running there, grouped by rank (Needs you, Stopped,
/// Working, Done, Idle; a group with no agent is left out). A tap on a row opens that agent's chat alone and Back returns
/// here; a row that needs the person ends in its own request button, which opens the whole request.
struct MachineAgentsView: View {
    let model: PhoneModel
    /// The agents to list: home's search narrows them.
    let include: (AgentRow) -> Bool
    /// Opens the chat of `row` on this machine.
    let open: (AgentRow) -> Void
    /// Opens the request `perm` of `row`.
    let request: (AgentRow, PermInfo) -> Void

    private func entry(_ row: AgentRow) -> AgentEntry {
        AgentEntry(id: row.id, title: row.space.paneNames[row.pane] ?? AgentInfo.title(of: row.harness), space: row.space.name, machine: "", state: row.rank.cardState)
    }

    @Namespace private var cards

    var body: some View {
        let rows = model.agentRows(scope: .all).filter(include)
        let groups = agentGroups(agents: rows.map { entry($0) })
        VStack(alignment: .leading, spacing: 0) {
            if rows.isEmpty {
                Text("No agents").racksFont(.caption)
                    .foregroundStyle(Racks.Tone.textTertiary.color)
                    .frame(maxWidth: .infinity).padding(.vertical, 24)
                    .accessibilityIdentifier("no agents")
            }
            // The same grouping and words the Mac's agent popover reads (`wheel-chat` `agent_groups`).
            // This view lists one machine's agents, so no card names it.
            ForEach(groups, id: \.heading) { group in
                Text(group.heading).racksFont(.sectionHeader)
                    .foregroundStyle(group.state == .needsYou ? Racks.Tone.needsYou.color : Racks.Tone.textSecondary.color)
                    .padding(.top, group.state == groups.first?.state ? 0 : 12).padding(.bottom, 4).padding(.horizontal, 4)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .accessibilityIdentifier("agent group \(group.heading)")
                    .transition(.opacity)
                VStack(spacing: 6) {
                    ForEach(group.cards, id: \.id) { card in
                        if let row = rows.first(where: { $0.id == card.id }) {
                            AgentViewRow(card: card, row: row, chat: model.chats[row.agent], open: { open(row) }, request: { perm in request(row, perm) })
                                .matchedGeometryEffect(id: card.id, in: cards)
                                .transition(.opacity)
                        }
                    }
                }
            }
        }
        // A card changing state slides to its new group, a new one fades in and a gone one fades out (the Mac's 0.22 s).
        .animation(.smooth(duration: 0.22), value: groups.map { "\($0.heading):\($0.cards.map(\.id))" })
        .onAppear {
            Log.info("home agents: \(model.serverName)[\(rows.map { "\($0.agent) in \($0.space.name)=\($0.rank.title)" }.joined(separator: ", "))]")
        }
    }
}

/// One agent's card: its program's logo, its conversation's title over where it runs; a waiting one adds the command
/// and its request button, a working one the agent's last message in a pill.
private struct AgentViewRow: View {
    let card: AgentCard
    let row: AgentRow
    let chat: AgentChat?
    let open: () -> Void
    let request: (PermInfo) -> Void

    private var needsYou: Bool { row.rank == .needsYou }

    var body: some View {
        HStack(spacing: 10) {
            Button(action: open) {
                HStack(alignment: .top, spacing: 10) {
                    PaneTile.agent(row.harness).image(size: 28).accessibilityHidden(true)
                    VStack(alignment: .leading, spacing: 2) {
                        Group {
                            // The Mac's order: the pane's name, else the conversation's title, else the agent.
                            if row.space.paneNames[row.pane] == nil, let chat { ChatTitle(chat: chat, fallback: card.title) } else { Text(card.title).font(.body.weight(.semibold)) }
                        }
                        .lineLimit(1)
                        .foregroundStyle(Racks.Tone.textPrimary.color)
                        Text(card.subtitle).racksFont(.caption).lineLimit(1)
                            .foregroundStyle(Racks.Tone.textTertiary.color)
                        if needsYou {
                            Text(row.perm?.shownTitle ?? row.rank.title).font(.system(size: 12.5, design: .monospaced)).lineLimit(1)
                                .foregroundStyle(Racks.Tone.needsYou.color)
                                .accessibilityIdentifier("agent state")
                        }
                        if row.rank == .working, let chat {
                            LastMessage(chat: chat, lines: 1)
                                .padding(.horizontal, 8).padding(.vertical, 3)
                                .background(Racks.Tone.textTertiary.color.opacity(0.14), in: Capsule())
                                .padding(.top, 3)
                        }
                    }
                    Spacer(minLength: 8)
                    CardMarkView(state: row.rank.cardState).padding(.top, 8)
                }
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityIdentifier("agentrow \(row.agent)")
            if needsYou, let perm = row.perm {
                Button { request(perm) } label: {
                    Image(systemName: "hand.raised.fill").font(.system(size: 17))
                        .foregroundStyle(Racks.Tone.needsYou.color)
                        .frame(width: Racks.Space.hitTarget, height: Racks.Space.hitTarget)
                        .background(Racks.Tone.needsYou.color.opacity(0.16), in: Circle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Request from \(card.title)")
                .accessibilityIdentifier("request \(row.agent)")
            }
        }
        .padding(.horizontal, 12).padding(.vertical, 8)
        .background(Racks.Tone.surfaceCard.color, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
        .overlay {
            if needsYou {
                RoundedRectangle(cornerRadius: 16, style: .continuous)
                    .strokeBorder(Racks.Tone.needsYou.color.opacity(0.7), lineWidth: 1)
            }
        }
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("agent view row \(row.agent)")
    }
}

/// What a card shows at its right besides its request button: three dots moving while it works, a green dot once it is done
/// (`wheel-chat` `card_mark` decides which; the Mac draws the same).
private struct CardMarkView: View {
    let state: CardState

    var body: some View {
        switch cardMark(state: state) {
        case .workingDots: WorkingDots(color: Racks.Tone.working.color).accessibilityElement().accessibilityLabel("Working").accessibilityIdentifier("working dots")
        case .doneDot: Circle().fill(Color.green).frame(width: 8, height: 8).accessibilityLabel("Done").accessibilityIdentifier("done dot")
        case .none, .request: EmptyView()
        }
    }
}

/// Three dots, each rising and fading in turn.
struct WorkingDots: View {
    let color: Color

    var body: some View {
        TimelineView(.animation) { context in
            let t = context.date.timeIntervalSinceReferenceDate
            HStack(spacing: 3) {
                ForEach(0..<3, id: \.self) { i in
                    let phase = (sin((t * 4) - Double(i) * 0.9) + 1) / 2
                    Circle().fill(color).frame(width: 5, height: 5).opacity(0.35 + 0.65 * phase)
                }
            }
        }
        .frame(width: 21, height: 8)
    }
}
