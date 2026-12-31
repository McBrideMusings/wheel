import Combine
import SwiftUI
import WheelKit
import WheelUI

/// Which agents a list shows: the shown space's, or every space's in every session.
enum AgentScope: Equatable { case space(String), all }

/// One agent, as a tile draws it: an agent pane, or a terminal pane running an agent the daemon has seen.
struct AgentRow: Identifiable {
    let pane: String
    let agent: String
    let harness: String
    let space: SpaceInfo
    let status: PaneStatus?
    let perm: PermInfo?
    /// The pane runs backgrounded, shown nowhere.
    let backgrounded: Bool
    var id: String { pane }

    /// Where the row sorts: waiting on a permission, then stopped, working, done, idle.
    var rank: StatusRank { status?.rank ?? .idle }
}

extension PhoneModel {
    /// Every agent in every space of every session, most in need first: a waiting request, then
    /// stopped, working, done, idle; layout order within a rank. `scope` narrows it to one
    /// space. Each agent's status comes from its space, its oldest waiting request from `perms`.
    func agentRows(scope: AgentScope) -> [AgentRow] {
        let listed = if case let .space(id) = scope { spaces.filter { $0.id == id } } else { spaces }
        let rows = listed.flatMap { space in
            space.ownedPanes.compactMap { pane -> AgentRow? in
                let agent: String, harness: String
                switch pane.kind {
                case let .agent(name, program, _): (agent, harness) = (name, program)
                case let .terminal(_, found?): (agent, harness) = (found.name, found.name)
                default: return nil
                }
                return AgentRow(pane: pane.id, agent: agent, harness: harness, space: space,
                                status: space.paneStatuses[pane.id], perm: perms.first { $0.agent == agent },
                                backgrounded: space.site(of: pane.id) == .backgrounded)
            }
        }
        return StatusRank.allCases.flatMap { rank in rows.filter { $0.rank == rank } }
    }
}

/// The panes list's agent tiles, in the order given.
struct AgentTiles: View {
    let model: PhoneModel
    let rows: [AgentRow]
    let done: () -> Void

    var body: some View {
        ForEach(rows) { row in
            AgentTile(model: model, row: row, chat: model.chats[row.agent], done: done)
        }
    }
}

/// One agent: its program's logo (orange when it needs the person), its conversation's title, the
/// system spinner while it works and its state at the right; then its last message to the person,
/// two lines, three while it waits. A tap opens the agent's pane.
private struct AgentTile: View {
    let model: PhoneModel
    let row: AgentRow
    let chat: AgentChat?
    let done: () -> Void

    private var needsYou: Bool { row.rank == .needsYou }

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Button(action: open) {
                VStack(alignment: .leading, spacing: 6) {
                    HStack(spacing: 8) {
                        PaneTile.agent(row.harness).image(size: 18).accessibilityHidden(true)
                        if let name = row.space.paneNames[row.pane] { Text(name).font(.body.weight(.semibold)).foregroundStyle(.primary) }
                        else if let chat { ChatTitle(chat: chat, fallback: AgentInfo.title(of: row.harness)) }
                        else { Text(AgentInfo.title(of: row.harness)).font(.body.weight(.semibold)) }
                        Spacer(minLength: 8)
                        if row.rank == .working {
                            ProgressView().controlSize(.small).accessibilityIdentifier("working spinner")
                        }
                        Text(row.rank.title).font(.caption)
                            .foregroundStyle(needsYou ? AnyShapeStyle(Color.orange) : AnyShapeStyle(.secondary))
                            .accessibilityIdentifier("tile state")
                    }
                    .lineLimit(1)
                    if let chat { LastMessage(chat: chat, lines: needsYou ? 3 : 2) }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityIdentifier("agentrow \(row.agent)")
        }
        .padding(14)
        .background(needsYou ? AnyShapeStyle(Color.orange.opacity(0.08)) : AnyShapeStyle(.background.secondary),
                    in: RoundedRectangle(cornerRadius: 14, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 14, style: .continuous)
            .strokeBorder(needsYou ? AnyShapeStyle(Color.orange.opacity(0.7)) : AnyShapeStyle(.quaternary)))
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("agent tile \(row.agent)")
    }

    private func open() {
        Log.info("panes list: open \(row.agent) in \(row.space.id)/\(row.pane)")
        model.focus(space: row.space.id, pane: row.pane)
        done()
    }
}

/// The conversation's title, held by wheeld; the agent's name until it has a first message.
struct ChatTitle: View {
    @ObservedObject var chat: AgentChat
    let fallback: String

    var body: some View {
        Text(chat.title ?? fallback).font(.body.weight(.semibold)).foregroundStyle(.primary)
    }
}

/// The agent's last message to the person: its latest reply in the transcript, never a tool call,
/// a thought or what the person sent. Read again only when a row is added or removed or the agent's
/// state changes (a turn ends), never per streamed chunk or draft keystroke.
struct LastMessage: View {
    let chat: AgentChat
    let lines: Int
    @State private var text: String?

    var body: some View {
        Group {
            if let text {
                Text(text).font(.subheadline).foregroundStyle(.secondary).lineLimit(lines)
                    .multilineTextAlignment(.leading)
                    .accessibilityIdentifier("last message")
            }
        }
        .onReceive(chat.$rows.combineLatest(chat.$state)) { _ in
            let latest = Self.text(in: chat.transcript.rows)
            if latest != text { text = latest }
        }
    }

    static func text(in rows: [TranscriptRow]) -> String? {
        for row in rows.reversed() {
            if case let .agent(message) = row.kind {
                let flat = message.split(whereSeparator: \.isNewline).joined(separator: " ").trimmingCharacters(in: .whitespaces)
                if !flat.isEmpty { return flat }
            }
        }
        return nil
    }
}
