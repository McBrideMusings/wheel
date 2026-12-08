import QuickLook
import Runestone
import SwiftUI
import TreeSitterBashRunestone
import TreeSitterCPPRunestone
import TreeSitterCRunestone
import TreeSitterCSSRunestone
import TreeSitterGoRunestone
import TreeSitterHTMLRunestone
import TreeSitterJSONRunestone
import TreeSitterJavaScriptRunestone
import TreeSitterLuaRunestone
import TreeSitterMarkdownRunestone
import TreeSitterPythonRunestone
import TreeSitterRubyRunestone
import TreeSitterRustRunestone
import TreeSitterSQLRunestone
import TreeSitterSwiftRunestone
import TreeSitterTOMLRunestone
import TreeSitterTSXRunestone
import TreeSitterTypeScriptRunestone
import TreeSitterYAMLRunestone
import UIKit
import UniformTypeIdentifiers
import WheelKit
import WheelUI

/// One Files pane's folder listings and open file (ADR-0068), read and written through the pane's wheeld:
/// `fs_list` and `fs_watch` on the socket, the file's bytes over `GET` and `PUT /file`.
@MainActor @Observable
final class FilesPaneModel {
    /// What `fs_changes` last answered: the files git reports changed, by path.
    struct Changes: Equatable {
        var repo: Bool
        var files: [String: FsChangedFile.Change]
        var error: String?
    }

    /// Which files the tree lists.
    enum Filter { case all, changed }

    /// What `fs_list` answered for one folder.
    struct Listing: Equatable {
        var entries: [FsEntry]
        var error: String?
    }

    /// The file the viewer shows.
    enum Shown {
        case loading
        /// Text in the editor. `readOnly` for a file over the cap, shown at its first `cap` bytes.
        case text(readOnly: Bool)
        case image(UIImage)
        /// A copy on this phone that Quick Look shows.
        case preview(URL)
        case failed(String)
    }

    /// The most of a file the editor holds; a bigger file opens read-only at its first this many bytes.
    static let cap = 10 << 20

    let pane: String
    private(set) var root: String
    /// The one file a one-file pane shows, relative to `root`; nil for a folder pane.
    private(set) var onlyFile: String?
    private(set) var listings: [String: Listing] = [:]
    var expanded: Set<String> = []
    /// The open file, relative to `root`. It stays open, and highlighted in the tree, while the tree shows.
    private(set) var open: String?
    /// The tree shows over the open file.
    private(set) var browsing = false
    private(set) var changes: Changes?
    var filter = Filter.all
    private(set) var shown: Shown = .loading
    /// The editor's text, and the text last read or saved: they differ while there are unsaved edits.
    var text = ""
    private(set) var savedText = ""
    /// The open file changed on disk while it held unsaved edits.
    private(set) var changedOnDisk = false
    /// The last save was refused because the file moved on since it was read.
    private(set) var conflict = false
    private(set) var saving = false
    /// The text a save in flight sends, so its own change event is known for what it is.
    private var sending: String?
    /// The file a save in flight writes; a change event for it waits for the save's answer, which carries its version.
    private var savingPath: String?
    /// A change event came for the file a save is writing: check it against the version the save wrote once it lands.
    private var recheckAfterSave = false
    /// Close the file once the save in flight lands.
    private var closeAfterSave = false
    private(set) var saveError: String?
    /// Bumped when the editor must take `text` again (a reload), not on each keystroke.
    private(set) var textVersion = 0
    /// Bumped on each copy Quick Look shows: a reload writes the same path, which Quick Look would not read again.
    private(set) var previewVersion = 0

    var edited: Bool { if case .text(false) = shown { text != savedText } else { false } }

    private var etag: String?
    private var listReqs: [UInt64: String] = [:]
    private var changesReq: UInt64?
    private var loadTask: Task<Void, Never>?
    private let client: () -> DaemonClient?
    private let files: () -> Files?
    private let has: (String) -> Bool

    /// `client` is the connection while there is one; `files` the HTTP side of it; `has` whether its wheeld handles an op.
    init(pane: String, root: String, file: String?, client: @escaping () -> DaemonClient?, files: @escaping () -> Files?,
         has: @escaping (String) -> Bool) {
        self.pane = pane
        self.root = root
        self.client = client
        self.files = files
        self.has = has
        self.onlyFile = file.map { Self.relative($0, to: root) }
    }

    static func relative(_ path: String, to root: String) -> String {
        let base = root.hasSuffix("/") ? root : root + "/"
        return path.hasPrefix(base) ? String(path.dropFirst(base.count)) : path
    }

    /// A new connection, or the pane's first showing: watch the folder, list what is shown, and open the one file.
    func connected() {
        guard let client = client() else { return }
        client.send(.fsWatch(req: client.req(), pane: pane))
        // A change made while no watch ran was never heard: read the open file again unless it holds edits.
        if let open {
            if !edited { openFile(open) }
        } else if let onlyFile {
            openFile(onlyFile)
        }
        if onlyFile == nil {
            for path in Set([""]).union(expanded) { list(path) }
            askChanges()
        }
    }

    /// Ask wheeld which files git reports changed; a wheeld without `fs_changes` leaves the tree with no filter or letters.
    private func askChanges() {
        guard let client = client(), has("fs_changes") else { return }
        let req = client.req()
        changesReq = req
        client.send(.fsChanges(req: req, pane: pane))
    }

    func changesAnswered(req: UInt64, repo: Bool, files: [FsChangedFile], error: String?) {
        guard req == changesReq else { return }
        changesReq = nil
        changes = Changes(repo: repo, files: Dictionary(files.map { ($0.path, $0.change) }, uniquingKeysWith: { a, _ in a }), error: error)
        if !repo { filter = .all }
        let letters = files.map { "\($0.change.letter) \($0.path)" }.joined(separator: ", ")
        Log.info("files pane \(pane): changes: repo \(repo), \(files.count) files [\(letters)]\(error.map { ", error \($0)" } ?? "")")
    }

    /// The pane now shows `root` (and `file`): a moved pane starts over.
    func moved(root: String, file: String?) {
        let only = file.map { Self.relative($0, to: root) }
        guard root != self.root || only != onlyFile else { return }
        self.root = root
        onlyFile = only
        listings = [:]
        expanded = []
        open = nil
        browsing = false
        changes = nil
        filter = .all
        connected()
    }

    func list(_ path: String) {
        guard let client = client() else { return }
        let req = client.req()
        listReqs[req] = path
        client.send(.fsList(req: req, pane: pane, path: path))
    }

    func listed(req: UInt64, path: String, entries: [FsEntry], error: String?) {
        guard listReqs.removeValue(forKey: req) != nil else { return }
        listings[path] = Listing(entries: entries, error: error)
        Log.info("files pane \(pane): listed \"\(path)\": \(entries.count) entries\(error.map { ", error \($0)" } ?? "")")
    }

    func toggle(_ dir: String) {
        if expanded.remove(dir) == nil {
            expanded.insert(dir)
            list(dir)
        }
    }

    /// Something under the folder changed: list again each folder held, and reload the open file or mark it.
    func changed(_ paths: [String]) {
        Log.info("files pane \(pane): changed \(paths)")
        if onlyFile == nil {
            for path in listings.keys where path == "" || expanded.contains(path) { list(path) }
            askChanges()
        }
        guard let open, paths.contains(open) || paths.contains("") else { return }
        // Until the save answers, its etag is unknown and a 200 would clear a bar raised now.
        if savingPath == open { recheckAfterSave = true; return }
        recheck(open)
    }

    /// Read the open file again only if its version moved past the one held: wheeld reports this editor's own save
    /// as a change too, and that must neither reload the editor nor raise the bar.
    private func recheck(_ path: String) {
        guard let files = files() else { return }
        let (pane, held) = (pane, etag)
        Task {
            guard let reply = try? await files.get(pane: pane, path: path, range: 0...Int64(Self.cap - 1), unless: held),
                  open == path, reply.status != 304 else { return }
            let now = String(data: reply.body, encoding: .utf8)
            if case .text = shown, let now, now == savedText || now == sending {
                etag = reply.header("etag")
                return
            }
            if edited {
                changedOnDisk = true
            } else if reply.status == 200 || reply.status == 206 {
                take(reply, path: path)
            } else {
                openFile(path)
            }
        }
    }

    /// Show the tree over the open file, which stays open and highlighted there.
    func browse() {
        browsing = true
        Log.info("files pane \(pane): tree over \(open ?? "no file")")
    }

    /// Drop the edits, back to the text last read or saved, and show the tree.
    func discardAndBrowse() {
        text = savedText
        textVersion += 1
        changedOnDisk = false
        conflict = false
        saveError = nil
        browse()
    }

    /// A tap on a file in the tree: the open one shows again as it was; another one opens.
    func tap(_ path: String) {
        if path == open, !isFailed {
            browsing = false
            Log.info("files pane \(pane): back to \(path)")
        } else {
            openFile(path)
        }
    }

    private var isFailed: Bool { if case .failed = shown { true } else { false } }

    func openFile(_ path: String) {
        loadTask?.cancel()
        open = path
        browsing = false
        shown = .loading
        changedOnDisk = false
        conflict = false
        saveError = nil
        guard let files = files() else { shown = .failed("Not connected"); return }
        let pane = pane
        loadTask = Task {
            do {
                var reply = try await files.get(pane: pane, path: path, range: 0...Int64(Self.cap - 1))
                // An empty file has no first byte to range over: it is read whole.
                if reply.status == 416 { reply = try await files.get(pane: pane, path: path) }
                guard !Task.isCancelled, self.open == path else { return }
                guard reply.status == 200 || reply.status == 206 else {
                    let said = String(decoding: reply.body, as: UTF8.self).trimmingCharacters(in: .whitespacesAndNewlines)
                    shown = .failed(said.isEmpty ? "wheeld answered \(reply.status)" : said)
                    Log.info("files pane \(pane): open \(path) refused: \(reply.status) \(said)")
                    return
                }
                take(reply, path: path)
            } catch {
                guard !Task.isCancelled, self.open == path else { return }
                shown = .failed(error.localizedDescription)
                Log.info("files pane \(pane): open \(path) failed: \(error.localizedDescription)")
            }
        }
    }

    private func take(_ reply: Files.Reply, path: String) {
        etag = reply.header("etag")
        let body = reply.body
        let total = reply.total ?? Int64(body.count)
        let ext = (path as NSString).pathExtension.lowercased()
        if ["png", "jpg", "jpeg", "gif", "heic", "webp", "bmp", "tiff"].contains(ext), total <= Self.cap, let image = UIImage(data: body) {
            shown = .image(image)
            Log.info("files pane \(pane): opened \(path) as image, \(body.count) bytes")
        } else if !Self.previewsByType(ext), !body.prefix(8192).contains(0),
                  let string = String(data: body, encoding: .utf8) ?? (total > Int64(body.count) ? Self.cutAtCharacter(body) : nil) {
            text = string
            savedText = string
            textVersion += 1
            shown = .text(readOnly: total > Int64(body.count))
            Log.info("files pane \(pane): opened \(path) as text, \(body.count) bytes, etag \(etag ?? "none")\(total > Int64(body.count) ? ", read-only" : "")")
        } else {
            Task { await preview(path: path) }
        }
    }

    /// A file whose extension names a known type that is not text (a PDF, a document, a movie): Quick Look shows it
    /// even when its bytes would read as text.
    static func previewsByType(_ ext: String) -> Bool {
        // An extension the editor colours is source, whatever else it names (`.ts` is also an MPEG transport stream).
        guard FileViewer.language(extension: ext) == nil, let type = UTType(filenameExtension: ext), !type.isDynamic else { return false }
        return !type.conforms(to: .text)
    }

    /// A read stopped at the cap can end inside a character: drop the cut one rather than call the file binary.
    private static func cutAtCharacter(_ body: Data) -> String? {
        for cut in 1...3 where body.count > cut {
            if let string = String(data: body.dropLast(cut), encoding: .utf8) { return string }
        }
        return nil
    }

    /// Fetch the whole file to a copy on this phone and show it in Quick Look.
    private func preview(path: String) async {
        guard let files = files() else { return }
        do {
            let dir = FileManager.default.temporaryDirectory.appending(path: "files/\(pane)", directoryHint: .isDirectory)
            try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
            let copy = dir.appending(path: (path as NSString).lastPathComponent)
            let status = try await files.download(pane: pane, path: path, to: copy)
            guard open == path else { return }
            guard status == 200 else { shown = .failed("wheeld answered \(status)"); return }
            previewVersion += 1
            shown = .preview(copy)
            let size = (try? FileManager.default.attributesOfItem(atPath: copy.path)[.size] as? Int) ?? 0
            Log.info("files pane \(pane): quick look \(path), \(size) bytes, copy \(previewVersion)")
        } catch {
            guard open == path else { return }
            shown = .failed(error.localizedDescription)
        }
    }

    /// Send the editor's text back. `force` writes over whatever version is on disk (`If-Match: *`); `close` closes
    /// the file once the save lands.
    func save(force: Bool = false, close: Bool = false) {
        guard let open, case .text(false) = shown, let files = files(), !saving else { return }
        saving = true
        saveError = nil
        closeAfterSave = close
        let body = Data(text.utf8)
        let sent = text
        sending = sent
        let pane = pane
        savingPath = open
        recheckAfterSave = false
        Task {
            defer {
                saving = false
                sending = nil
                savingPath = nil
                if recheckAfterSave, !conflict, self.open == open {
                    recheckAfterSave = false
                    recheck(open)
                }
            }
            do {
                let reply = try await files.put(pane: pane, path: open, ifMatch: force ? "*" : etag, body: body)
                Log.info("files pane \(pane): saved \(open): status \(reply.status), etag \(reply.header("etag") ?? "none")")
                guard self.open == open else { return }
                switch reply.status {
                case 200, 201, 204:
                    etag = reply.header("etag")
                    savedText = sent
                    conflict = false
                    changedOnDisk = false
                    if closeAfterSave, !edited { browse() }
                case 412:
                    conflict = true
                default:
                    let said = String(decoding: reply.body, as: UTF8.self).trimmingCharacters(in: .whitespacesAndNewlines)
                    saveError = said.isEmpty ? "wheeld answered \(reply.status)" : said
                }
            } catch {
                saveError = error.localizedDescription
            }
        }
    }

    /// Drop the edits and read the file as it is on disk.
    func takeTheirs() {
        if let open { openFile(open) }
    }
}

/// A Files pane's page: the folder's tree, and a file's viewer over it once one is open.
struct FilesPage: View {
    let files: FilesPaneModel

    var body: some View {
        if files.open != nil, !files.browsing {
            FileViewer(files: files)
        } else {
            FilesTree(files: files)
        }
    }
}

/// The folder's tree in the Racks look (R-Files): an All files / Changed · N filter while the folder is in a git repository,
/// 40 pt rows with git's letter in grey at the right, and the open file's row on `select.navy`.
private struct FilesTree: View {
    let files: FilesPaneModel

    var body: some View {
        VStack(spacing: 0) {
            if let changes = files.changes, changes.repo {
                filter(changed: changes.files.count)
            }
            ScrollView {
                LazyVStack(spacing: Racks.Files.rowGap) {
                    if files.filter == .changed, let changes = files.changes {
                        changedRows(changes)
                    } else if let listing = files.listings[""] {
                        if let error = listing.error {
                            note(error)
                        } else if listing.entries.isEmpty {
                            note("Empty folder")
                        }
                        rows("", depth: 0)
                    } else {
                        ProgressView().frame(maxWidth: .infinity).padding(.top, Racks.Space.gapLarge)
                    }
                }
                .padding(.horizontal, Racks.Files.side)
                .padding(.top, Racks.Files.top)
            }
            .accessibilityIdentifier("files tree")
        }
        .background(Racks.Tone.bgPane.color)
    }

    private func filter(changed: Int) -> some View {
        HStack(spacing: 0) {
            segment("All files", .all, id: "files filter all")
            segment("Changed · \(changed)", .changed, id: "files filter changed")
        }
        .padding(Racks.Files.filterInset)
        .frame(height: Racks.Files.filterHeight)
        .background(Capsule().fill(Racks.Tone.surfaceControl.color))
        .overlay(Capsule().strokeBorder(Racks.Tone.lineHairline.color, lineWidth: Racks.Chat.hairline))
        .padding(.horizontal, Racks.Space.listSide)
        .padding(.top, Racks.Files.filterTop)
        .padding(.bottom, Racks.Files.filterBottom)
    }

    private func segment(_ title: String, _ filter: FilesPaneModel.Filter, id: String) -> some View {
        let on = files.filter == filter
        return Button { files.filter = filter } label: {
            Text(title).racksFont(.segment).lineLimit(1)
                .foregroundStyle((on ? Racks.Tone.textPrimary : Racks.Tone.textSecondary).color)
                .frame(maxWidth: .infinity, maxHeight: .infinity)
                .background(Capsule().fill(on ? Racks.Tone.surfaceSelected.color : .clear))
                .contentShape(Capsule())
        }
        .buttonStyle(.plain)
        .accessibilityIdentifier(id)
        .accessibilityAddTraits(on ? .isSelected : [])
    }

    private func note(_ text: String) -> some View {
        Text(text).racksFont(.treeRow).foregroundStyle(Racks.Tone.textTertiary.color)
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.horizontal, Racks.Files.rowSide)
            .frame(height: Racks.Space.treeRow)
    }

    private func rows(_ dir: String, depth: Int) -> AnyView {
        // git's own folder is never a file to browse.
        AnyView(ForEach((files.listings[dir]?.entries ?? []).filter { !(dir.isEmpty && $0.name == ".git") }, id: \.name) { entry in
            let path = dir.isEmpty ? entry.name : "\(dir)/\(entry.name)"
            TreeRow(name: entry.name, folder: nil, kind: entry.kind, expanded: files.expanded.contains(path), depth: depth,
                    change: files.changes?.files[path], open: files.open == path) {
                switch entry.kind {
                case .dir: files.toggle(path)
                case .file: files.tap(path)
                case .other: break
                }
            }
            .accessibilityIdentifier("file \(path)")
            if entry.kind == .dir, files.expanded.contains(path) {
                rows(path, depth: depth + 1)
            }
        })
    }

    /// Every changed file, by path, each naming the folder it is in; a deleted one is listed and cannot open.
    @ViewBuilder private func changedRows(_ changes: FilesPaneModel.Changes) -> some View {
        if let error = changes.error {
            note(error)
        } else if changes.files.isEmpty {
            note("No changes")
        }
        ForEach(changes.files.keys.sorted(), id: \.self) { path in
            let change = changes.files[path]
            let folder = (path as NSString).deletingLastPathComponent
            TreeRow(name: (path as NSString).lastPathComponent, folder: folder.isEmpty ? nil : folder,
                    kind: change == .deleted ? .other : .file, expanded: false, depth: 0, change: change, open: files.open == path) {
                files.tap(path)
            }
            .accessibilityIdentifier("file \(path)")
        }
    }
}

/// One 40 pt row of the Files tree: a folder's chevron, its icon, the name (and, in the Changed list, the folder it is in
/// after it) and git's letter in grey at the right.
private struct TreeRow: View {
    let name: String
    let folder: String?
    let kind: FsEntry.Kind
    let expanded: Bool
    let depth: Int
    let change: FsChangedFile.Change?
    let open: Bool
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            HStack(spacing: Racks.Space.gapSmall) {
                Group {
                    if kind == .dir {
                        Image(systemName: expanded ? "chevron.down" : "chevron.right")
                            .font(.system(size: Racks.Files.chevron * 0.85, weight: .semibold))
                            .foregroundStyle(Racks.Tone.textTertiary.color)
                    }
                }
                .frame(width: Racks.Files.chevron)
                Image(systemName: kind == .dir ? "folder" : "doc")
                    .font(.system(size: Racks.Files.icon * 0.85))
                    .foregroundStyle((kind == .dir ? Racks.Tone.textSecondary : Racks.Tone.textTertiary).color)
                    .frame(width: Racks.Files.icon)
                HStack(spacing: Racks.Space.gapSmall) {
                    Text(name).foregroundStyle((kind == .other ? Racks.Tone.textTertiary : Racks.Tone.textPrimary).color)
                        .layoutPriority(1)
                    if let folder {
                        Text(folder).foregroundStyle(Racks.Tone.textTertiary.color).truncationMode(.head)
                    }
                }
                .racksFont(.treeRow).lineLimit(1).truncationMode(.middle)
                Spacer(minLength: 0)
                if let change {
                    Text(change.letter).racksFont(.toolOutput).foregroundStyle(Racks.Tone.textSecondary.color)
                        .accessibilityHidden(true)
                }
            }
            .padding(.leading, Racks.Files.rowSide + CGFloat(depth) * Racks.Files.indent)
            .padding(.trailing, Racks.Files.rowSide)
            .frame(height: Racks.Space.treeRow)
            .background(RoundedRectangle(cornerRadius: Racks.Files.rowRadius).fill(open ? Racks.Tone.selectNavy.color : .clear))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .disabled(kind == .other)
        .accessibilityValue(change.map { "\($0.rawValue)" } ?? "")
        .accessibilityAddTraits(open ? .isSelected : [])
    }
}

private struct FileViewer: View {
    let files: FilesPaneModel
    /// Back was tapped with unsaved edits: they are saved or discarded first, never dropped by the tap.
    @State private var leaving = false

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 12) {
                if files.onlyFile == nil {
                    Button { if files.edited { leaving = true } else { files.browse() } } label: { Image(systemName: "chevron.left") }
                        .accessibilityLabel("Files")
                        .accessibilityIdentifier("files back")
                        .confirmationDialog("\((files.open as NSString?)?.lastPathComponent ?? "This file") has unsaved edits", isPresented: $leaving, titleVisibility: .visible) {
                            Button("Save") { files.save(close: true) }.accessibilityIdentifier("files leave save")
                            Button("Discard edits", role: .destructive) { files.discardAndBrowse() }.accessibilityIdentifier("files leave discard")
                            Button("Cancel", role: .cancel) {}
                        }
                }
                Text((files.open.map { ($0 as NSString).lastPathComponent } ?? "") + (files.edited ? " •" : ""))
                    .font(.headline).lineLimit(1).truncationMode(.middle)
                Spacer()
                if case .text(readOnly: true) = files.shown {
                    Text("Read-only: first 10 MB").font(.caption).foregroundStyle(.secondary)
                } else if case .text = files.shown {
                    Button(files.saving ? "Saving…" : "Save") { files.save() }
                        .disabled(!files.edited || files.saving)
                        .accessibilityIdentifier("files save")
                }
            }
            .padding(.horizontal, 16)
            .padding(.vertical, 8)
            if files.changedOnDisk || files.conflict {
                HStack {
                    Text(files.conflict ? "The file changed since you opened it." : "The file changed on disk.").font(.callout)
                    Spacer()
                    Button("Keep mine") { files.save(force: true) }
                    Button("Take theirs") { files.takeTheirs() }
                }
                .padding(.horizontal, 16).padding(.vertical, 6)
                .background(.yellow.opacity(0.2))
                .accessibilityIdentifier("files conflict")
            }
            if let error = files.saveError {
                Text(error).font(.callout).foregroundStyle(.red).padding(.horizontal, 16)
            }
            content.frame(maxWidth: .infinity, maxHeight: .infinity)
        }
    }

    @ViewBuilder private var content: some View {
        switch files.shown {
        case .loading:
            ProgressView()
        case let .text(readOnly):
            CodeEditor(files: files, readOnly: readOnly, language: Self.language(extension: ((files.open ?? "") as NSString).pathExtension.lowercased()))
                .accessibilityIdentifier("files editor")
        case let .image(image):
            ScrollView([.horizontal, .vertical]) { Image(uiImage: image) }.accessibilityIdentifier("files image")
        case let .preview(url):
            QuickLookView(url: url).id(files.previewVersion).accessibilityIdentifier("files quick look")
        case let .failed(why):
            Text(why).foregroundStyle(.secondary).padding()
        }
    }

    /// The grammar for a file whose extension (lowercased) is `ext`.
    static func language(extension ext: String) -> TreeSitterLanguage? {
        switch ext {
        case "swift": .swift
        case "rs": .rust
        case "js", "mjs", "cjs", "jsx": .javaScript
        case "ts", "mts", "cts": .typeScript
        case "tsx": .tsx
        case "py": .python
        case "json": .json
        case "md", "markdown": .markdown
        case "sh", "bash", "zsh": .bash
        case "toml": .toml
        case "yml", "yaml": .yaml
        case "html", "htm": .html
        case "css": .css
        case "go": .go
        case "c", "h": .c
        case "cc", "cpp", "cxx", "hpp", "hh", "m", "mm": .cpp
        case "lua", "luau": .lua
        case "sql": .sql
        case "rb": .ruby
        default: nil
        }
    }
}

/// Runestone's text view, holding the model's text and colouring it with the code theme.
private struct CodeEditor: UIViewRepresentable {
    let files: FilesPaneModel
    let readOnly: Bool
    let language: TreeSitterLanguage?

    func makeCoordinator() -> Coordinator { Coordinator(files: files) }

    func makeUIView(context: Context) -> TextView {
        let view = TextView()
        view.editorDelegate = context.coordinator
        view.backgroundColor = OceanTheme.background
        view.showLineNumbers = true
        view.lineSelectionDisplayType = .line
        view.isLineWrappingEnabled = false
        view.isFindInteractionEnabled = true
        view.autocorrectionType = .no
        view.autocapitalizationType = .none
        view.smartQuotesType = .no
        view.smartDashesType = .no
        view.keyboardDismissMode = .interactive
        view.contentInsetAdjustmentBehavior = .never
        return view
    }

    func updateUIView(_ view: TextView, context: Context) {
        view.isEditable = !readOnly
        let key = "\(files.open ?? "")#\(files.textVersion)"
        guard context.coordinator.shown != key else { return }
        context.coordinator.shown = key
        let theme = OceanTheme()
        view.setState(language.map { TextViewState(text: files.text, theme: theme, language: $0) } ?? TextViewState(text: files.text, theme: theme))
    }

    @MainActor final class Coordinator: NSObject, @preconcurrency TextViewDelegate {
        let files: FilesPaneModel
        var shown = ""
        init(files: FilesPaneModel) { self.files = files }
        func textViewDidChange(_ textView: TextView) { files.text = textView.text }
    }
}

/// The base16-ocean dark palette the Mac's editor and the chat's code blocks use (ADR-0068's code colours).
private final class OceanTheme: Runestone.Theme {
    static let background = color(0x2b303b)
    private static let (red, orange, yellow, green, cyan, blue, purple, brown, comment, fg) =
        (color(0xbf616a), color(0xd08770), color(0xebcb8b), color(0xa3be8c), color(0x96b5b4), color(0x8fa1b3), color(0xb48ead), color(0xab7967), color(0x65737e), color(0xc0c5ce))

    private static func color(_ rgb: Int) -> UIColor {
        UIColor(red: CGFloat((rgb >> 16) & 0xff) / 255, green: CGFloat((rgb >> 8) & 0xff) / 255, blue: CGFloat(rgb & 0xff) / 255, alpha: 1)
    }

    let font = UIFont.monospacedSystemFont(ofSize: 13, weight: .regular)
    let textColor = fg
    let gutterBackgroundColor = background
    let gutterHairlineColor = color(0x343d46)
    let lineNumberColor = comment
    let lineNumberFont = UIFont.monospacedSystemFont(ofSize: 11, weight: .regular)
    let selectedLineBackgroundColor = color(0x343d46)
    let selectedLinesLineNumberColor = fg
    let selectedLinesGutterBackgroundColor = color(0x343d46)
    let invisibleCharactersColor = comment
    let pageGuideHairlineColor = color(0x343d46)
    let pageGuideBackgroundColor = background
    let markedTextBackgroundColor = color(0x4f5b66)

    /// The same capture-name colours as the Mac's `highlight_theme` (clients/gpui/src/view/files.rs).
    func textColor(for highlightName: String) -> UIColor? {
        switch highlightName {
        case "attribute", "constructor", "type": Self.yellow
        case "boolean", "constant", "number": Self.orange
        case "comment", "comment.doc": Self.comment
        case "embedded": Self.brown
        case "function", "link_text", "title": Self.blue
        case "keyword": Self.purple
        case "label", "property", "tag", "variable.special", "variable.builtin": Self.red
        case "link_uri", "punctuation.special", "string.escape", "string.regex", "string.special", "string.special.symbol": Self.cyan
        case "string", "text.literal": Self.green
        default:
            // A dotted name the table lacks takes its first part's colour (`function.method` is a function).
            highlightName.contains(".") ? textColor(for: String(highlightName.split(separator: ".")[0])) : nil
        }
    }
}

/// Quick Look's preview of a file copied onto this phone.
private struct QuickLookView: UIViewControllerRepresentable {
    let url: URL

    func makeCoordinator() -> Source { Source(url: url) }

    func makeUIViewController(context: Context) -> QLPreviewController {
        let controller = QLPreviewController()
        controller.dataSource = context.coordinator
        return controller
    }

    func updateUIViewController(_ controller: QLPreviewController, context: Context) {
        guard context.coordinator.url != url else { return }
        context.coordinator.url = url
        controller.reloadData()
    }

    final class Source: NSObject, QLPreviewControllerDataSource {
        var url: URL
        init(url: URL) { self.url = url }
        func numberOfPreviewItems(in controller: QLPreviewController) -> Int { 1 }
        func previewController(_ controller: QLPreviewController, previewItemAt index: Int) -> QLPreviewItem { url as NSURL }
    }
}
