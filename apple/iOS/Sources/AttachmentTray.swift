import AVFoundation
import Foundation
import Observation
import Photos
import UIKit
import UniformTypeIdentifiers
import WheelKit
import WheelUI

/// The files one agent pane's composer holds for its next message. Each is uploaded to the Mac
/// (`Uploads`) as soon as it is picked, one at a time so only one file's bytes are in flight; once
/// stored, its Mac path goes into the message at send. Removing one cancels its upload or deletes
/// the stored file.
@MainActor @Observable
final class AttachmentTray {
    struct Item {
        var chip: ComposerAttachment
        /// The bytes as they will be sent, kept until the Mac stores them so a failure can retry.
        var data: Data?
        var stored: UploadedFile?
    }

    let pane: String
    /// The agent the pane shows and the conversation it is on, as the last layout said.
    var agent: String
    @ObservationIgnored var conversation: String?
    private(set) var items: [Item] = []
    /// The most the tray holds in bytes not yet stored on the Mac, or the server's file limit when
    /// that is larger, so many picks fail their chips rather than having iOS end the app for its
    /// memory. A file read from disk is mapped, so it is not all in memory.
    static let maxHeld = 200 << 20
    /// The largest file this pane's server takes, as it last said.
    @ObservationIgnored var limit: () -> Int = { Uploads.defaultMaxBytes }
    var maxBytes: Int { limit() }
    /// Where uploads go: set by the model at each connect, nil while there is no connection.
    @ObservationIgnored var uploads: (() -> Uploads?)?
    @ObservationIgnored private var running: (id: UUID, task: Task<Void, Never>)?
    /// Stored files whose chips went while no delete could reach the Mac, deleted at the next connect.
    @ObservationIgnored private var undeleted: [String] = []

    init(pane: String, agent: String) {
        self.pane = pane
        self.agent = agent
    }

    /// Bytes held for uploads not yet stored.
    private var held: Int { items.reduce(0) { $0 + ($1.data?.count ?? 0) } }

    var chips: [ComposerAttachment] { items.map(\.chip) }

    /// The stored files' paths, in the order they were picked; complete only when `ready`.
    var paths: [String] { items.compactMap(\.stored?.path) }

    var ready: Bool { items.allSatisfy { $0.chip.state == .ready } }
    /// No chip is still uploading: each is ready or has failed.
    var settled: Bool { !items.contains { if case .uploading = $0.chip.state { true } else { false } } }

    /// Add a file the person picked, already in the form it is sent in.
    func add(_ data: Data, name: String, isImage: Bool) {
        fill(expect(name), data, name: name, isImage: isImage)
    }

    /// A chip for a file whose bytes are still being read; Send waits for it.
    func expect(_ name: String) -> UUID {
        let id = UUID()
        items.append(Item(chip: ComposerAttachment(id: id, name: name, detail: "reading", thumbnail: nil, state: .uploading(nil)), data: nil))
        return id
    }

    /// The bytes of the chip `expect` made; nothing when the person has taken it out since.
    func fill(_ id: UUID, _ data: Data, name: String, isImage: Bool = false, thumbnail: Data? = nil) {
        guard items.contains(where: { $0.chip.id == id }) else { return }
        let thumbnail = isImage ? Self.thumbnail(data) : thumbnail
        Log.info("attach \(name): \(data.count) bytes\(isImage ? ", image" : "")")
        var refused: String?
        if data.count > maxBytes {
            refused = "over \(maxBytes >> 20) MB"
            Log.info("upload \(name) refused here: \(data.count) bytes is over \(maxBytes >> 20) MB")
        } else if held + data.count > max(Self.maxHeld, maxBytes) {
            refused = "send or remove the others first"
            Log.info("upload \(name) held back: \(held) bytes already waiting")
        }
        update(id) {
            $0.chip = ComposerAttachment(id: id, name: name, detail: refused == nil ? "waiting" : Self.size(data.count), thumbnail: thumbnail,
                                         state: refused.map { .failed($0) } ?? .uploading(nil))
            $0.data = refused == nil ? data : nil
        }
        next()
    }

    /// The chip `expect` made, when its bytes never came.
    func lost(_ id: UUID, name: String, why: String) {
        Log.info("attach \(name) failed: \(why)")
        update(id) {
            $0.chip.detail = ""
            $0.chip.state = .failed(why)
        }
    }

    /// Whether chip `id` was turned down and holds no bytes to try again with.
    func refused(_ id: UUID) -> Bool {
        items.contains { $0.chip.id == id && $0.data == nil && $0.stored == nil }
    }

    /// A file too large to read in, shown failed without its bytes ever loaded.
    func addTooLarge(name: String, bytes: Int) {
        Log.info("upload \(name) refused here: \(bytes) bytes is over \(maxBytes >> 20) MB")
        items.append(Item(chip: ComposerAttachment(id: UUID(), name: name, detail: Self.size(bytes), thumbnail: nil,
                                                   state: .failed("over \(maxBytes >> 20) MB")), data: nil))
    }

    /// A pick that could not be read on the phone.
    func addUnreadable(name: String, why: String) {
        Log.info("attach \(name) failed: \(why)")
        items.append(Item(chip: ComposerAttachment(id: UUID(), name: name, detail: "", thumbnail: nil, state: .failed(why)), data: nil))
    }

    func remove(_ id: UUID) {
        guard let at = items.firstIndex(where: { $0.chip.id == id }) else { return }
        let item = items.remove(at: at)
        if running?.id == id {
            running?.task.cancel()
            running = nil
            Log.info("upload \(item.chip.name) cancelled")
        }
        if let stored = item.stored {
            delete(stored.name)
        }
        next()
    }

    /// Delete the files removed while the Mac could not be reached: called at each connect.
    func connected() {
        let names = undeleted
        undeleted = []
        names.forEach(delete)
    }

    /// Delete stored file `name` on the Mac, or keep it for the next connect when the Mac cannot
    /// be reached now.
    private func delete(_ name: String) {
        guard let uploads = uploads?() else {
            undeleted.append(name)
            Log.info("upload \(name) to delete at the next connect")
            return
        }
        let pane = pane
        Task { [self] in
            do {
                try await uploads.delete(name: name, pane: pane)
                Log.info("upload \(name) deleted on the Mac")
            } catch let refused as UploadFailed {
                Log.info("upload \(name) not deleted on the Mac: \(refused.reason)")
            } catch {
                // The Mac never answered: the connection broke on the way.
                undeleted.append(name)
                Log.info("upload \(name) not deleted on the Mac yet (\(error.localizedDescription)); trying at the next connect")
            }
        }
    }

    func retry(_ id: UUID) {
        guard let at = items.firstIndex(where: { $0.chip.id == id }), items[at].data != nil else { return }
        items[at].chip.state = .uploading(nil)
        items[at].chip.detail = "waiting"
        next()
    }

    /// Empty the tray once its paths went out in a message; the files stay on the Mac for the agent.
    func sent() {
        running?.task.cancel()
        running = nil
        items = []
    }

    /// Start the oldest waiting upload when none runs.
    private func next() {
        guard running == nil,
              let item = items.first(where: { $0.chip.state == .uploading(nil) && $0.stored == nil && $0.data != nil }),
              let data = item.data
        else { return }
        let id = item.chip.id
        let name = item.chip.name
        guard let uploads = uploads?() else {
            update(id) { $0.chip.state = .failed("not connected to the Mac; tap to try again") }
            return
        }
        let pane = pane
        update(id) { $0.chip.detail = "0 of \(Self.size(data.count))" }
        // The task holds the tray until the upload ends; removing the chip or sending cancels it.
        let task = Task { [self] in
            let started = Date()
            do {
                let stored = try await uploads.upload(data, name: name, pane: pane) { [tray = self] fraction in
                    Task { @MainActor in
                        tray.update(id) {
                            // A redraw per two percent, not per slice.
                            guard case let .uploading(was) = $0.chip.state, fraction - (was ?? 0) >= 0.02 || fraction >= 1 else { return }
                            $0.chip.state = .uploading(fraction)
                            $0.chip.detail = "\(Self.size(Int(Double(data.count) * fraction))) of \(Self.size(data.count))"
                        }
                    }
                }
                Log.info("upload \(name): stored at \(stored.path), \(stored.bytes) bytes in \(Int(Date().timeIntervalSince(started) * 1000)) ms")
                // Its chip went while the Mac finished storing it: the file goes too.
                guard items.contains(where: { $0.chip.id == id }) else {
                    delete(stored.name)
                    return
                }
                finish(id) {
                    $0.stored = stored
                    $0.data = nil
                    $0.chip.state = .ready
                    $0.chip.detail = Self.size(stored.bytes)
                }
            } catch is CancellationError {
                return
            } catch {
                let why = (error as? UploadFailed)?.reason ?? error.localizedDescription
                Log.info("upload \(name) failed: \(why)")
                finish(id) { $0.chip.state = .failed(why) }
            }
        }
        running = (id, task)
    }

    private func finish(_ id: UUID, _ change: (inout Item) -> Void) {
        update(id, change)
        if running?.id == id { running = nil }
        next()
    }

    private func update(_ id: UUID, _ change: (inout Item) -> Void) {
        guard let at = items.firstIndex(where: { $0.chip.id == id }) else { return }
        change(&items[at])
    }

    static func size(_ bytes: Int) -> String {
        ByteCountFormatter.string(fromByteCount: Int64(bytes), countStyle: .file)
    }

    private static func thumbnail(_ data: Data) -> Data? {
        UIImage(data: data)?.preparingThumbnail(of: CGSize(width: 96, height: 96))?.jpegData(compressionQuality: 0.7)
    }
}

/// Turning what a picker hands over into what is sent.
@MainActor
enum AttachmentMedia {
    /// The image types an agent reads as they are; any other image is sent as JPEG.
    private static let kept: [UTType] = [.png, .jpeg, .gif, .webP]

    /// `data` as it should go to the Mac, with its name: an image in a type an agent cannot show
    /// (HEIC, TIFF, …) becomes a JPEG and its name ends `.jpg`; everything else is unchanged.
    static func prepared(_ data: Data, name: String, type: UTType?) -> (data: Data, name: String, isImage: Bool) {
        guard let type, type.conforms(to: .image) else { return (data, name, false) }
        if kept.contains(where: { type.conforms(to: $0) }) { return (data, name, true) }
        guard let jpeg = UIImage(data: data)?.jpegData(compressionQuality: 0.9) else { return (data, name, false) }
        let base = (name as NSString).deletingPathExtension
        Log.info("converted \(name) (\(type.identifier), \(data.count) bytes) to JPEG, \(jpeg.count) bytes")
        return (jpeg, (base.isEmpty ? "photo" : base) + ".jpg", true)
    }

    /// Read a file the document picker (or a check) named and add it to `tray`, refusing one over
    /// the limit before reading it.
    static func addFile(_ url: URL, to tray: AttachmentTray) {
        if ChatImages.isVideoTarget(url.lastPathComponent) {
            addVideo(url, to: tray)
            return
        }
        let scoped = url.startAccessingSecurityScopedResource()
        defer { if scoped { url.stopAccessingSecurityScopedResource() } }
        let name = url.lastPathComponent
        let values = try? url.resourceValues(forKeys: [.fileSizeKey, .contentTypeKey])
        if let bytes = values?.fileSize, bytes > tray.maxBytes {
            tray.addTooLarge(name: name, bytes: bytes)
            return
        }
        do {
            let data = try Data(contentsOf: url, options: .mappedIfSafe)
            let type = values?.contentType ?? UTType(filenameExtension: url.pathExtension)
            let ready = prepared(data, name: name, type: type)
            tray.add(ready.data, name: ready.name, isImage: ready.isImage)
        } catch {
            tray.addUnreadable(name: name, why: "cannot read it: \(error.localizedDescription)")
        }
    }

    /// A video, sent as it is, its chip showing its first frame. With `consume`, `url` is a copy
    /// of ours, deleted once read.
    /// `chip` is one already waiting for these bytes. A video just filmed exists nowhere else, so
    /// one the tray refuses is saved to Photos.
    static func addVideo(_ url: URL, to tray: AttachmentTray, name: String? = nil, chip: UUID? = nil, consume: Bool = false, filmed: Bool = false) {
        let name = name ?? url.lastPathComponent
        let scoped = url.startAccessingSecurityScopedResource()
        let done = {
            if scoped { url.stopAccessingSecurityScopedResource() }
            if consume { try? FileManager.default.removeItem(at: url) }
        }
        if let bytes = try? url.resourceValues(forKeys: [.fileSizeKey]).fileSize, bytes > tray.maxBytes {
            if let chip {
                tray.lost(chip, name: name, why: "over \(tray.maxBytes >> 20) MB")
            } else {
                tray.addTooLarge(name: name, bytes: bytes)
            }
            if filmed { Task { await keep(url); done() } } else { done() }
            return
        }
        let id = chip ?? tray.expect(name)
        Task {
            defer { done() }
            let generator = AVAssetImageGenerator(asset: AVURLAsset(url: url))
            generator.appliesPreferredTrackTransform = true
            generator.maximumSize = CGSize(width: 0, height: 192)
            let frame = try? await generator.image(at: .zero).image
            do {
                let data = try Data(contentsOf: url, options: .mappedIfSafe)
                tray.fill(id, data, name: name, thumbnail: frame.flatMap { UIImage(cgImage: $0).jpegData(compressionQuality: 0.7) })
                if filmed, tray.refused(id) { await keep(url) }
            } catch {
                tray.lost(id, name: name, why: "cannot read it: \(error.localizedDescription)")
            }
        }
    }

    private static func keep(_ video: URL) async {
        do {
            try await PHPhotoLibrary.shared().performChanges {
                _ = PHAssetChangeRequest.creationRequestForAssetFromVideo(atFileURL: video)
            }
            Log.info("filmed video saved to Photos")
        } catch {
            Log.info("filmed video not saved to Photos: \(error.localizedDescription)")
        }
    }

    /// A camera photo, sent as JPEG.
    static func addPhoto(_ image: UIImage, to tray: AttachmentTray) {
        guard let jpeg = image.jpegData(compressionQuality: 0.9) else {
            tray.addUnreadable(name: "photo.jpg", why: "the camera gave no image")
            return
        }
        tray.add(jpeg, name: "Photo-\(stamp()).jpg", isImage: true)
    }

    /// Pictures pasted into the composer, which carry no name: each gets its chip at once, in their
    /// order, and its bytes when the clipboard hands them over.
    static func addPasted(_ drops: [ComposerDrop], to tray: AttachmentTray) {
        let stamp = stamp()
        for (n, drop) in drops.enumerated() {
            switch drop {
            case let .file(url): addFile(url, to: tray)
            case let .pasted(item):
                let base = drops.count == 1 ? "Pasted-\(stamp)" : "Pasted-\(stamp)-\(n + 1)"
                // The item lists its kinds best first. A GIF keeps its motion; a kind an agent cannot
                // read is converted on the way in.
                let types = item.registeredTypeIdentifiers.compactMap { UTType($0) }.filter { $0.conforms(to: .image) }
                guard let type = types.first(where: { $0 == .gif }) ?? types.first(where: kept.contains) ?? types.first else {
                    tray.addUnreadable(name: base, why: "the clipboard gave no image")
                    continue
                }
                let name = "\(base).\(type.preferredFilenameExtension ?? "png")"
                let id = tray.expect(name)
                _ = item.loadDataRepresentation(forTypeIdentifier: type.identifier) { data, error in
                    let why = error?.localizedDescription ?? "the clipboard gave no image"
                    Task { @MainActor in
                        guard let data else { return tray.lost(id, name: name, why: why) }
                        let ready = prepared(data, name: name, type: type)
                        tray.fill(id, ready.data, name: ready.name, isImage: ready.isImage)
                    }
                }
            }
        }
    }

    /// A name for a picked photo, which carries none of its own.
    static func stamp() -> String {
        let format = DateFormatter()
        format.dateFormat = "yyyyMMdd-HHmmss"
        format.locale = Locale(identifier: "en_US_POSIX")
        return format.string(from: Date())
    }
}
