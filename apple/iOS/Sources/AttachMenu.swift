import PhotosUI
import SwiftUI
import UIKit
import UniformTypeIdentifiers
import WheelKit
import WheelUI

/// The composer's + on the phone (HANDOFF.md §4.6): Photo Library (pictures and videos, several at once), Take Photo or Video where the device has a camera, and Choose
/// File, when wheeld takes uploads; then Clear chat, which asks first, where the harness resets on `/clear`. The model
/// is picked in the sheet the composer's model button opens (`ModelButton`).
/// Every pick lands in the pane's `AttachmentTray`.
struct AttachMenu: View {
    let tray: AttachmentTray
    /// Whether wheeld takes uploads: without, the menu holds Clear chat alone.
    let canAttach: Bool
    /// Starts the conversation over; nil for a harness that does not reset on `/clear`, which gets no Clear chat.
    let clear: (() -> Void)?
    @State private var photosOpen = false
    @State private var cameraOpen = false
    @State private var filesOpen = false
    @State private var confirmClear = false
    @State private var picked: [PhotosPickerItem] = []
    @Environment(\.composerBlur) private var blurComposer

    var body: some View {
        Menu {
            Group { items }
                // A menu draws under the keyboard's window, so opening it drops the keyboard (wheel-eg4e.19.40).
                .onAppear { blurComposer() }
        } label: {
            Image(systemName: "plus").composerRound()
        }
        .accessibilityLabel("Attach")
        .confirmationDialog("Clear this chat?", isPresented: $confirmClear, titleVisibility: .visible) {
            Button("Clear chat", role: .destructive) { clear?() }
                .accessibilityIdentifier("confirm clear chat")
        } message: {
            Text("The agent starts a new conversation.")
        }
        // `.current` hands a video over as it was filmed; a HEIC is converted to JPEG here (`prepared`).
        .photosPicker(isPresented: $photosOpen, selection: $picked, maxSelectionCount: 10, matching: .any(of: [.images, .videos]),
                      preferredItemEncoding: .current)
        .onChange(of: picked) { _, items in
            guard !items.isEmpty else { return }
            picked = []
            Task { await load(items) }
        }
        .fileImporter(isPresented: $filesOpen, allowedContentTypes: [.item], allowsMultipleSelection: true) { result in
            switch result {
            case let .success(urls): for url in urls { AttachmentMedia.addFile(url, to: tray) }
            case let .failure(error): Log.info("file picker failed: \(error.localizedDescription)")
            }
        }
        .fullScreenCover(isPresented: $cameraOpen) {
            CameraPicker(took: { image in AttachmentMedia.addPhoto(image, to: tray) },
                         filmed: { url in AttachmentMedia.addVideo(url, to: tray, name: "Video-\(AttachmentMedia.stamp()).mov", filmed: true) })
                .ignoresSafeArea()
        }
    }

    @ViewBuilder private var items: some View {
        if canAttach {
            Button("Photo Library", systemImage: "photo.on.rectangle") { photosOpen = true }
            if UIImagePickerController.isSourceTypeAvailable(.camera) {
                Button("Take Photo or Video", systemImage: "camera") { cameraOpen = true }
            }
            Button("Choose File", systemImage: "folder") { filesOpen = true }
            Divider()
        }
        if clear != nil {
            Button("Clear chat", systemImage: "trash") { confirmClear = true }
        }
    }

    /// Read each picked photo or video in order and add it.
    private func load(_ items: [PhotosPickerItem]) async {
        let stamp = AttachmentMedia.stamp()
        for (n, item) in items.enumerated() {
            let type = item.supportedContentTypes.first
            if item.supportedContentTypes.contains(where: { $0.conforms(to: .movie) }) {
                let name = "Video-\(stamp)-\(n + 1).\(type?.preferredFilenameExtension ?? "mov")"
                // The chip is there while Photos fetches the video, so Send waits for it.
                let chip = tray.expect(name)
                do {
                    if let movie = try await item.loadTransferable(type: PickedMovie.self) {
                        AttachmentMedia.addVideo(movie.url, to: tray, name: name, chip: chip, consume: true)
                    } else {
                        tray.lost(chip, name: name, why: "Photos gave no data")
                    }
                } catch {
                    tray.lost(chip, name: name, why: error.localizedDescription)
                }
                continue
            }
            let ext = type?.preferredFilenameExtension ?? "jpg"
            let name = items.count == 1 ? "Photo-\(stamp).\(ext)" : "Photo-\(stamp)-\(n + 1).\(ext)"
            do {
                guard let data = try await item.loadTransferable(type: Data.self) else {
                    tray.addUnreadable(name: name, why: "Photos gave no data")
                    continue
                }
                let ready = AttachmentMedia.prepared(data, name: name, type: type)
                tray.add(ready.data, name: ready.name, isImage: ready.isImage)
            } catch {
                tray.addUnreadable(name: name, why: error.localizedDescription)
            }
        }
    }
}

/// A picked video as a file of our own: Photos removes its copy when the import returns.
private struct PickedMovie: Transferable {
    let url: URL

    static var transferRepresentation: some TransferRepresentation {
        FileRepresentation(importedContentType: .movie) { received in
            let copy = URL.temporaryDirectory.appending(path: "\(UUID().uuidString).\(received.file.pathExtension)")
            try FileManager.default.copyItem(at: received.file, to: copy)
            return PickedMovie(url: copy)
        }
    }
}

/// The system camera, for one photo or video. SwiftUI has no camera picker of its own.
private struct CameraPicker: UIViewControllerRepresentable {
    let took: (UIImage) -> Void
    let filmed: (URL) -> Void
    @Environment(\.dismiss) private var dismiss

    func makeUIViewController(context: Context) -> UIImagePickerController {
        let picker = UIImagePickerController()
        picker.sourceType = .camera
        picker.mediaTypes = [UTType.image.identifier, UTType.movie.identifier]
        picker.videoQuality = .typeHigh
        picker.delegate = context.coordinator
        return picker
    }

    func updateUIViewController(_: UIImagePickerController, context _: Context) {}

    func makeCoordinator() -> Coordinator { Coordinator(self) }

    final class Coordinator: NSObject, UIImagePickerControllerDelegate, UINavigationControllerDelegate {
        let parent: CameraPicker
        init(_ parent: CameraPicker) { self.parent = parent }

        func imagePickerController(_: UIImagePickerController, didFinishPickingMediaWithInfo info: [UIImagePickerController.InfoKey: Any]) {
            if let movie = info[.mediaURL] as? URL {
                parent.filmed(movie)
            } else if let image = info[.originalImage] as? UIImage {
                parent.took(image)
            }
            parent.dismiss()
        }

        func imagePickerControllerDidCancel(_: UIImagePickerController) {
            parent.dismiss()
        }
    }
}
