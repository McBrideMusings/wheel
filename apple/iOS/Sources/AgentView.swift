import SwiftUI
import WheelKit
import WheelUI

/// One machine's agents as the carousel's second view: every agent running there, grouped by rank (Needs you, Stopped,
/// Working, Done, Idle; a group with no agent is left out). A tap on a row opens that agent's chat alone and Back returns
/// here; a row that needs the person ends in its own request button, which opens the whole request.
struct MachineAgentsView: View {
    let model: PhoneModel
    /// Opens the chat of `row` on this machine.
    let open: (AgentRow) -> Void
    /// Opens the request `perm` of `row`.
    let request: (AgentRow, PermInfo) -> Void

    var body: some View {
        let rows = model.agentRows(scope: .all)
        VStack(alignment: .leading, spacing: 0) {
            if rows.isEmpty {
                Text("No agents").racksFont(.caption)
                    .foregroundStyle(Racks.Tone.textTertiary.color)
                    .frame(maxWidth: .infinity).padding(.vertical, 24)
                    .accessibilityIdentifier("no agents")
            }
            ForEach(StatusRank.allCases) { rank in
                let group = rows.filter { $0.rank == rank }
                if !group.isEmpty {
                    HStack {
                        Text(rank.title).racksFont(.sectionHeader)
                            .foregroundStyle(rank == .needsYou ? Racks.Tone.needsYou.color : Racks.Tone.textSecondary.color)
                        Spacer()
                        Text("\(group.count)").racksFont(.caption).foregroundStyle(Racks.Tone.textTertiary.color)
                    }
                    .padding(.top, 14).padding(.bottom, 6).padding(.horizontal, 4)
                    .accessibilityIdentifier("agent group \(rank.title)")
                    VStack(spacing: 6) {
                        ForEach(group) { row in
                            AgentViewRow(row: row, open: { open(row) }, request: { perm in request(row, perm) })
                        }
                    }
                }
            }
        }
        .onAppear {
            Log.info("home agents: \(model.serverName)[\(rows.map { "\($0.agent) in \($0.space.name)=\($0.rank.title)" }.joined(separator: ", "))]")
        }
    }
}

private struct AgentViewRow: View {
    let row: AgentRow
    let open: () -> Void
    let request: (PermInfo) -> Void

    private var needsYou: Bool { row.rank == .needsYou }

    var body: some View {
        HStack(spacing: 10) {
            Button(action: open) {
                HStack(spacing: 10) {
                    PaneTile.agent(row.harness).image(size: 28).accessibilityHidden(true)
                    VStack(alignment: .leading, spacing: 2) {
                        HStack(spacing: 6) {
                            Text(row.agent).font(.system(size: 15, weight: .semibold)).lineLimit(1)
                                .foregroundStyle(Racks.Tone.textPrimary.color)
                            Text(row.space.name).racksFont(.caption).lineLimit(1)
                                .foregroundStyle(Racks.Tone.textTertiary.color)
                        }
                        stateLine
                    }
                    Spacer(minLength: 8)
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
                .accessibilityLabel("Request from \(row.agent)")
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

    /// What the agent is doing: the command it waits to run in the needs-you colour, working with the three dots, or its rank.
    @ViewBuilder private var stateLine: some View {
        switch row.rank {
        case .needsYou:
            Text(row.perm?.title ?? row.rank.title).font(.system(size: 12.5, design: .monospaced)).lineLimit(1)
                .foregroundStyle(Racks.Tone.needsYou.color)
                .accessibilityIdentifier("agent state")
        case .working:
            HStack(spacing: 5) {
                WorkingDots(color: Racks.Tone.working.color)
                Text(row.rank.title).racksFont(.caption).foregroundStyle(Racks.Tone.working.color)
            }
            .accessibilityElement(children: .combine)
            .accessibilityIdentifier("agent state")
        case .stopped:
            Text(row.rank.title).racksFont(.caption).foregroundStyle(Racks.Tone.stopped.color)
                .accessibilityIdentifier("agent state")
        case .done:
            Text(row.rank.title).racksFont(.caption).foregroundStyle(Racks.Tone.done.color)
                .accessibilityIdentifier("agent state")
        case .idle:
            Text(row.rank.title).racksFont(.caption).foregroundStyle(Racks.Tone.textSecondary.color)
                .accessibilityIdentifier("agent state")
        }
    }
}

/// The three-dot working mark the chat's status line draws: each dot rises and fades in turn.
struct WorkingDots: View {
    let color: Color

    var body: some View {
        TimelineView(.animation) { context in
            let t = context.date.timeIntervalSinceReferenceDate
            HStack(spacing: 3) {
                ForEach(0..<3, id: \.self) { i in
                    let phase = (sin((t * 4) - Double(i) * 0.9) + 1) / 2
                    Circle().fill(color).frame(width: 4, height: 4).opacity(0.35 + 0.65 * phase)
                }
            }
        }
        .frame(width: 20, height: 6)
        .accessibilityHidden(true)
    }
}
