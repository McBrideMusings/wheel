import Combine
import SwiftUI
import WheelKit
import WheelUI

/// Which agents a list shows: the shown space's, or every space's in every session.
enum AgentScope: Equatable { case thisSpace, all }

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
    /// stopped, working, done, idle; layout order within a rank. `scope` narrows it to the shown
    /// space. Each agent's status comes from its space, its oldest waiting request from `perms`.
    func agentRows(scope: AgentScope) -> [AgentRow] {
        let listed = scope == .all ? spaces : spaces.filter { $0.id == active }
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

/// Home's eye: every agent on every paired server as one flat column of full-width tiles, most in need first within a
/// server, under the server's name when more than one is paired. A tile carries no status dot and nothing an agent
/// declares through the person's own skills: only its pane's status, its conversation's title, its chat and its request.
struct AgentsList: View {
    let servers: ServerList
    /// Where the list shows, for phone.log.
    let place: String
    /// Closes the sheet once a tile has focused its pane on `server`, and shows that server.
    let done: (_ server: PhoneModel) -> Void

    var body: some View {
        let lists = servers.servers.map { (server: $0, rows: $0.agentRows(scope: .all)) }
        ScrollView {
            VStack(alignment: .leading, spacing: 10) {
                if lists.allSatisfy({ $0.rows.isEmpty }) {
                    Text("No agents")
                        .font(.subheadline).foregroundStyle(.secondary)
                        .frame(maxWidth: .infinity).padding(.vertical, 24)
                        .accessibilityIdentifier("no agents")
                }
                ForEach(lists.filter { !$0.rows.isEmpty }, id: \.server.id) { list in
                    if servers.servers.count > 1 {
                        Text(list.server.serverName).font(.subheadline.weight(.semibold)).foregroundStyle(.secondary)
                    }
                    AgentTiles(model: list.server, rows: list.rows, place: place) { done(list.server) }
                }
            }
            .padding(.horizontal, 16).padding(.vertical, 12)
        }
        .accessibilityIdentifier("agents list")
        .onAppear {
            Log.info("\(place): \(lists.map { "\($0.server.serverName)[\($0.rows.map { "\($0.agent) in \($0.space.name)=\($0.rank.title)" }.joined(separator: ", "))]" }.joined(separator: " "))")
        }
    }
}

/// The agents' tiles in the order given. `showsState` puts each one's state, and a backgrounded tag, where the space
/// would be: the panes list lists one space's agents.
struct AgentTiles: View {
    let model: PhoneModel
    let rows: [AgentRow]
    let place: String
    var showsState = false
    let done: () -> Void

    var body: some View {
        ForEach(rows) { row in
            AgentTile(model: model, row: row, chat: model.chats[row.agent], place: place, showsState: showsState, done: done)
        }
    }
}

/// One agent: its program's logo (orange when it needs the person), its conversation's title, the
/// system spinner while it works and its space at the right; then its last message to the person,
/// two lines, three while it waits. A waiting request adds the command and Deny, Allow and an
/// open control. A tap anywhere else opens the agent's pane.
private struct AgentTile: View {
    let model: PhoneModel
    let row: AgentRow
    let chat: AgentChat?
    let place: String
    let showsState: Bool
    let done: () -> Void

    private var needsYou: Bool { row.rank == .needsYou }
    private var waiting: PermInfo? { needsYou ? row.perm : nil }

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Button(action: open) {
                VStack(alignment: .leading, spacing: 6) {
                    HStack(spacing: 8) {
                        AgentLogo(agent: row.harness, tint: needsYou ? .orange : nil).frame(width: 18, height: 18)
                        if let chat { ChatTitle(chat: chat, fallback: row.agent) } else { Text(row.agent).font(.body.weight(.semibold)) }
                        if showsState, row.backgrounded {
                            Text("backgrounded").font(.caption2).foregroundStyle(.secondary)
                                .padding(.horizontal, 5).padding(.vertical, 1)
                                .overlay(RoundedRectangle(cornerRadius: 4).strokeBorder(.quaternary))
                                .accessibilityIdentifier("tile backgrounded")
                        }
                        Spacer(minLength: 8)
                        if row.rank == .working {
                            ProgressView().controlSize(.small).accessibilityIdentifier("working spinner")
                        }
                        if showsState {
                            Text(row.rank.title).font(.caption)
                                .foregroundStyle(needsYou ? AnyShapeStyle(Color.orange) : AnyShapeStyle(.secondary))
                                .accessibilityIdentifier("tile state")
                        } else {
                            Label(row.space.name, systemImage: "folder")
                                .font(.caption).foregroundStyle(.secondary)
                                .labelStyle(SpaceLabelStyle())
                        }
                    }
                    .lineLimit(1)
                    if let chat { LastMessage(chat: chat, lines: needsYou ? 3 : 2) }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityIdentifier("agentrow \(row.agent)")
            if let perm = waiting {
                if perm.isQuestion {
                    Text(perm.title).font(.subheadline).lineLimit(3)
                } else {
                    Text(perm.title).font(.footnote.monospaced()).foregroundStyle(.orange).lineLimit(3)
                        .accessibilityIdentifier("tile command")
                }
                TileChoices(perm: perm, answer: model.answer, open: open)
            }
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
        Log.info("\(place): open \(row.agent) in \(row.space.id)/\(row.pane)")
        model.focus(space: row.space.id, pane: row.pane)
        done()
    }
}

/// The space at a tile's right: the folder icon before the name, both muted.
private struct SpaceLabelStyle: LabelStyle {
    func makeBody(configuration: Configuration) -> some View {
        HStack(spacing: 4) { configuration.icon; configuration.title }
    }
}

/// The conversation's title, held by wheeld; the agent's name until it has a first message.
private struct ChatTitle: View {
    @ObservedObject var chat: AgentChat
    let fallback: String

    var body: some View {
        Text(chat.title ?? fallback).font(.body.weight(.semibold)).foregroundStyle(.primary)
    }
}

/// A waiting request's answers on a tile: Deny, a filled Allow and an open control, equal and 44 pt
/// tall. A question has no Deny or Allow: the open control takes the person to its choices.
private struct TileChoices: View {
    let perm: PermInfo
    let answer: (PermInfo, String) -> Void
    let open: () -> Void

    var body: some View {
        HStack(spacing: 10) {
            if !perm.isQuestion {
                if let deny = PermissionKey.deny.option(in: perm) {
                    Button { answer(perm, deny.id) } label: { Text("Deny").frame(maxWidth: .infinity, minHeight: 44) }
                        .buttonStyle(.bordered)
                        .accessibilityIdentifier("tile deny")
                }
                if let allow = PermissionKey.allow.option(in: perm) {
                    Button { answer(perm, allow.id) } label: { Text("Allow").frame(maxWidth: .infinity, minHeight: 44) }
                        .buttonStyle(.borderedProminent)
                        .accessibilityIdentifier("tile allow")
                }
            }
            Button(action: open) { Image(systemName: "eye").frame(maxWidth: .infinity, minHeight: 44) }
                .buttonStyle(.bordered)
                .accessibilityLabel("Open")
                .accessibilityIdentifier("tile open")
        }
        .controlSize(.large)
    }
}

/// The agent's last message to the person: its latest reply in the transcript, never a tool call,
/// a thought or what the person sent. Read again only when a row is added or removed or the agent's
/// state changes (a turn ends), never per streamed chunk or draft keystroke.
private struct LastMessage: View {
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
