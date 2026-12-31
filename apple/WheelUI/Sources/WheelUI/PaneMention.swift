import SwiftUI
import WheelChat
import WheelKit

/// What the composer's `@` list offers and draws (the rules are `wheel-chat`'s `mention`, ADR-0067).
public struct PaneMentions {
    /// Every pane of every connected server, gathered only while a draft ends in `@` words.
    public var panes: () -> [PaneEntry]
    /// The server and space of the agent the composer writes to.
    public var server: String
    public var space: String
    /// The pane's tile, `side` points square.
    public var tile: (PaneEntry, CGFloat) -> AnyView
    /// The server's mark beside a row's place; nil with one server.
    public var mark: ((PaneEntry) -> AnyView)?

    public init(panes: @escaping () -> [PaneEntry], server: String, space: String,
                tile: @escaping (PaneEntry, CGFloat) -> AnyView, mark: ((PaneEntry) -> AnyView)? = nil) {
        self.panes = panes
        self.server = server
        self.space = space
        self.tile = tile
        self.mark = mark
    }
}

/// The chips drafts hold, by the tag each reads as in the text. App-wide, so a draft kept while its
/// pane's agent is replaced still sends its panes.
@MainActor
public final class PaneChipDrafts {
    public static let shared = PaneChipDrafts()

    struct Entry {
        var chip: PaneChip
        var block: String
        /// The machine the chip names: the pane's, when it is not the agent's.
        var machine: String?
        var tile: PlatformImage?
    }

    private(set) var chips: [String: Entry] = [:]

    /// The chips made so far, as `wheel-chat` reads them.
    private var all: [DraftChip] { chips.map { DraftChip(tag: $0.key, chip: $0.value.chip, block: $0.value.block) } }

    /// Remember `pane` of `kind` for an agent on `server`; returns its tag.
    func add(_ chip: PaneChip, kind: String, server: String, tile: PlatformImage?) -> String {
        let tag = mentionTag(chip: chip, taken: all)
        keep(DraftChip(tag: tag, chip: chip, block: paneBlock(chip: chip, kind: kind)), server: server, tile: tile)
        return tag
    }

    private func keep(_ made: DraftChip, server: String, tile: PlatformImage?) {
        chips[made.tag] = Entry(chip: made.chip, block: made.block,
                                machine: made.chip.serverId == server || made.chip.serverName.isEmpty ? nil : made.chip.serverName,
                                tile: tile ?? chips[made.tag]?.tile)
    }

    /// `draft` holding reference blocks (a message taken back, or a copied chip pasted), with each
    /// block as its chip; nil when it holds none.
    func collapse(_ draft: String, mentions: PaneMentions) -> String? {
        guard let back = mentionCollapsed(draft: draft, taken: all) else { return nil }
        let panes = mentions.panes()
        for made in back.chips {
            let found = panes.first { $0.serverId == made.chip.serverId && $0.pane == made.chip.pane }
            // A pane that is gone still gets the tile of an unknown one.
            keep(made, server: mentions.server, tile: mentions.image(found ?? PaneEntry(
                serverKey: made.chip.serverId, serverId: made.chip.serverId, serverName: made.chip.serverName, spaceId: "", spaceName: "",
                sessionName: "", order: 0, pane: made.chip.pane, name: made.chip.name, kind: "", agent: made.chip.agent, program: "", folder: "")))
        }
        UILog.info("composer: \(back.chips.count) pane blocks became chips")
        return back.draft
    }

    /// `text` as it is sent: each chip as its short tag, then each pane's reference block.
    public func expanded(_ text: String) -> String {
        mentionExpanded(draft: text, chips: all.filter { text.contains($0.tag) })
    }
}

extension PaneMentions {
    /// The tile drawn once, for a chip inside the text.
    @MainActor func image(_ pane: PaneEntry) -> PlatformImage? {
        let renderer = ImageRenderer(content: tile(pane, 18))
        renderer.scale = 3
        #if os(iOS)
        return renderer.uiImage
        #else
        return renderer.nsImage
        #endif
    }
}

extension PaneEntry {
    var chip: PaneChip { PaneChip(serverName: serverName, serverId: serverId, pane: pane, agent: agent, name: name) }
}

/// One row of the `@` list: the tile, the name with the typed words lit, then where the pane is.
struct MentionRowView: View {
    let mentions: PaneMentions
    let entry: PaneEntry
    let row: MentionRow

    private func lit(_ runs: [Run]) -> AttributedString {
        runs.reduce(into: AttributedString()) { out, run in
            var part = AttributedString(run.text)
            if run.hit {
                part.foregroundColor = Racks.Tone.accent.color
                part.inlinePresentationIntent = .stronglyEmphasized
            }
            out += part
        }
    }

    var body: some View {
        HStack(spacing: 8) {
            mentions.tile(entry, 18)
            VStack(alignment: .leading, spacing: 0) {
                Text(lit(row.name)).font(ChatFont.body).lineLimit(1)
                if let dim = row.dim {
                    Text(dim).font(ChatFont.meta).foregroundStyle(.secondary).lineLimit(1).truncationMode(.middle)
                }
            }
            .layoutPriority(1)
            Spacer(minLength: 0)
            mentions.mark?(entry)
            Text(lit(row.place)).font(ChatFont.meta).foregroundStyle(.secondary).lineLimit(1)
        }
    }
}
