import SwiftUI
import WheelKit
import WheelUI

/// A pane's folder chooser: recent folders over a search field, newest nearest the thumb. A name narrows them; a path
/// lists that folder's subfolders, with the folder itself under them. A tap chooses.
struct FolderSheet: View {
    let model: PhoneModel
    /// The pane's folder now, marked in the list.
    let current: String
    let choose: (String) -> Void
    @Environment(\.dismiss) private var dismiss
    @State private var query = ""

    var body: some View {
        let pick = pick
        VStack(spacing: Racks.Space.gap) {
            HStack {
                Text("Folder").font(.title3.weight(.bold))
                Spacer()
                Button { dismiss() } label: {
                    Image(systemName: "xmark").frame(width: Racks.Chat.headerControl, height: Racks.Chat.headerControl)
                        .racksControl(Circle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Close")
                .accessibilityIdentifier("folder close")
            }
            ScrollView {
                VStack(spacing: 0) {
                    if let missing = pick.missing {
                        note("No folder at \(missing)")
                    } else if pick.folders.isEmpty, pick.use == nil {
                        note(query.isEmpty ? "No recent folders" : listing ? "Looking…" : "No folder matches")
                    }
                    ForEach(pick.folders, id: \.self) { row($0) }
                    if let use = pick.use { useRow(use) }
                }
                .background(Racks.Tone.surfaceCard.color)
                .clipShape(RoundedRectangle(cornerRadius: 16))
            }
            .defaultScrollAnchor(.bottom)
            .scrollDismissesKeyboard(.interactively)
            HStack(spacing: 10) {
                Image(systemName: "magnifyingglass").foregroundStyle(Racks.Tone.textSecondary.color)
                TextField("Search or type a path", text: $query)
                    .textInputAutocapitalization(.never)
                    .autocorrectionDisabled()
                    .submitLabel(.go)
                    .onSubmit { if !query.isEmpty, let folder = pick.use ?? pick.folders.last { take(folder) } }
                    .accessibilityIdentifier("folder search")
            }
            .padding(.horizontal, 16)
            .frame(height: 48)
            .background(Racks.Tone.surfaceRaised.color, in: Capsule())
        }
        .padding(16)
        .foregroundStyle(Racks.Tone.textPrimary.color)
        .environment(\.colorScheme, .dark)
        .presentationDetents([.medium, .large])
        .presentationDragIndicator(.visible)
        .presentationBackground(Racks.Tone.surfaceSheet.color)
        .task {
            model.askFolders()
            await drive()
        }
        .onChange(of: query) { _, new in
            Log.info("new space search \"\(new)\": \(self.pick.folders.map { CommandPalette.lastComponent(of: $0) }.joined(separator: ", "))")
            // A path query lists that folder's subfolders: ask for them.
            if let (parent, _) = CommandPalette.splitPath(new) {
                let key = CommandPalette.listingKey(parent)
                if model.folderListings[key] == nil { model.askDirList(key) }
            }
        }
        .onDisappear { model.stopAskingFolders() }
    }

    private var openSpaces: [CommandPalette.OpenSpace] {
        model.spaces.map { CommandPalette.OpenSpace(id: $0.id, name: $0.name, dir: $0.dir) }
    }

    private var pick: FolderPick {
        FolderPick.of(spaces: openSpaces, recents: model.recentDirs, roots: model.folderRoots,
                      listings: model.folderListings, query: query)
    }

    /// A typed path whose folder wheeld has not listed yet.
    private var listing: Bool {
        CommandPalette.splitPath(query).map { model.folderListings[CommandPalette.listingKey($0.parent)] == nil } ?? false
    }

    private func note(_ text: String) -> some View {
        Text(text).foregroundStyle(Racks.Tone.textSecondary.color).frame(maxWidth: .infinity, minHeight: 56)
    }

    private func row(_ path: String) -> some View {
        let shown = FolderPick.tilde(path)
        let name = CommandPalette.lastComponent(of: path)
        let parent = FolderPick.up(from: shown).map { $0.count > 1 ? String($0.dropLast()) : $0 } ?? ""
        let marks = [parent, path == current ? "current" : "", openSpaces.contains { $0.dir == path } ? "open" : ""]
        return Button { take(path) } label: {
            label(icon: "folder", title: name, detail: marks.filter { !$0.isEmpty }.joined(separator: " · "), marked: path == current)
        }
        .buttonStyle(.plain)
        .background(path == current ? Racks.Tone.selectNavy.color : .clear)
        .overlay(alignment: .bottom) { Racks.Tone.lineHairline.color.frame(height: Racks.Chat.hairline) }
    }

    private func useRow(_ folder: String) -> some View {
        HStack(spacing: 0) {
            Button { take(folder) } label: {
                label(icon: "checkmark", title: "Use this folder", detail: FolderPick.tilde(folder), marked: false)
            }
            .buttonStyle(.plain)
            if let up = FolderPick.up(from: folder) {
                Button { query = up } label: {
                    Image(systemName: "arrow.up").frame(width: 52, height: 56).contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Up a folder")
            }
        }
        .background(Racks.Tone.selectNavy.color)
    }

    private func label(icon: String, title: String, detail: String, marked: Bool) -> some View {
        HStack(spacing: 14) {
            Image(systemName: icon).foregroundStyle(Racks.Tone.textSecondary.color).frame(width: 22)
            VStack(alignment: .leading, spacing: 2) {
                Text(title).lineLimit(1)
                Text(detail).font(.footnote).foregroundStyle(Racks.Tone.textSecondary.color).lineLimit(1).truncationMode(.middle)
            }
            Spacer(minLength: 0)
            if marked { Image(systemName: "checkmark").foregroundStyle(Racks.Tone.accent.color) }
        }
        .padding(.horizontal, 16)
        .frame(minHeight: 56)
        .contentShape(Rectangle())
    }

    private func take(_ folder: String) {
        choose(folder)
        dismiss()
    }

    /// Checks drive the sheet through `WHEEL_NEW_SPACE`: `search:<text>` types into the search field, `browse:<path>`
    /// types that folder's path, `create:<path>` types it and presses Use this folder.
    private func drive() async {
        #if DEBUG
        guard let spec = ProcessInfo.processInfo.environment["WHEEL_NEW_SPACE"] else { return }
        try? await Task.sleep(for: .seconds(1))
        if spec.hasPrefix("search:") {
            for _ in 0 ..< 20 where model.folderListings.isEmpty { try? await Task.sleep(for: .milliseconds(500)) }
            query = String(spec.dropFirst("search:".count))
        } else if spec.hasPrefix("browse:") {
            query = String(spec.dropFirst("browse:".count)) + "/"
        } else if spec.hasPrefix("create:") {
            let folder = String(spec.dropFirst("create:".count))
            query = folder + "/"
            try? await Task.sleep(for: .seconds(1))
            take(folder)
        }
        #endif
    }
}
