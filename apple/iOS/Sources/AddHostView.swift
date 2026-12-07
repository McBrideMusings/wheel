import AVFoundation
import SwiftUI
import WheelKit
import WheelUI

/// Add Remote Host, as the Mac's panel works: one field and one line under it. An https:// address,
/// then that host's pairing code, scanned or pasted; a tailnet node's address pairs at once, since
/// the node knows this phone by its Tailscale login. Return adds (ADR-0062).
struct AddHostView: View {
    let model: PhoneModel
    let servers: ServerList
    /// Opened as a sheet from home, beside the hosts already saved; false: `model` is a saved host
    /// that refuses this phone, which is paired again or forgotten.
    var adding = false
    @Environment(\.dismiss) private var dismiss
    @State private var draft = ""
    /// The typed address whose pairing code the field now takes.
    @State private var codeFor: URL?
    /// The tailnet address being paired, which takes no code.
    @State private var reaching: URL?
    @State private var problem: String?
    @State private var scanning = false
    /// A code was submitted on this step: only then is the model's answer this step's.
    @State private var submitted = false
    @FocusState private var focused: Bool

    var body: some View {
        NavigationStack {
            ScrollView {
                VStack(spacing: Racks.Space.gap) {
                    field
                    Text(line.text).racksFont(.caption)
                        .foregroundStyle(line.isError ? Racks.Tone.stopped.color : Racks.Tone.textSecondary.color)
                        .multilineTextAlignment(.center)
                        .lineLimit(5)
                        .frame(maxWidth: .infinity, minHeight: 56)
                        .accessibilityIdentifier("host hint")
                    // Always laid out, so nothing under it moves between the steps.
                    Button("Scan the Code", systemImage: "qrcode.viewfinder") { scanning = true }
                        .buttonStyle(.bordered)
                        .accessibilityIdentifier("scan code")
                        .opacity(codeFor == nil ? 0 : 1)
                        .disabled(codeFor == nil)
                        .accessibilityHidden(codeFor == nil)
                    if !adding {
                        ForEach(servers.servers.filter { $0 !== model }) { other in
                            Button { servers.show(other) } label: { ServerMark(model: other) }
                                .frame(minHeight: Racks.Space.hitTarget)
                                .accessibilityIdentifier("show server \(other.serverName)")
                        }
                        Button("Forget \(model.serverName)", role: .destructive) { servers.remove(model) }
                            .frame(minHeight: Racks.Space.hitTarget)
                            .accessibilityIdentifier("forget server")
                    }
                }
                .frame(maxWidth: .infinity)
                .padding(.horizontal, Racks.Space.listSide)
            }
            .background(Racks.Tone.bgList.color.ignoresSafeArea())
            .navigationTitle("Add Remote Host")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    if codeFor != nil {
                        Button("Back") { back() }
                    } else if adding {
                        Button("Cancel") { dismiss() }
                    }
                }
            }
            .sheet(isPresented: $scanning) {
                QRScanner { code in
                    scanning = false
                    pair(code)
                }
                .ignoresSafeArea()
            }
            .onAppear { focused = true }
        }
        .preferredColorScheme(.dark)
    }

    private var field: some View {
        CapsuleField {
            TextField(codeFor == nil ? "https://host" : "Pairing code", text: $draft)
                .keyboardType(codeFor == nil ? .URL : .asciiCapable)
                .submitLabel(.go)
                .focused($focused)
                .onSubmit { submit() }
                .onChange(of: draft) { _, _ in problem = nil }
                .accessibilityIdentifier("host field")
        }
    }

    /// The one line under the field: what to type, then Pairing… or what went wrong in its place.
    private var line: (text: String, isError: Bool) {
        let host = (codeFor ?? reaching)?.host()
        if let problem { return (problem, true) }
        if submitted {
            if model.certificateMismatch { return ("The certificate at \(host ?? model.serverName) does not match", true) }
            if let why = model.pairProblem { return (why, true) }
            if model.isTrying {
                if case let .unreachable(why) = model.connection { return ("Cannot reach \(host ?? model.serverName): \(why)", true) }
                return ("Pairing…", false)
            }
        }
        if codeFor != nil, let host { return ("Paste the pairing code from \(host)", false) }
        if !adding, model.certificateMismatch { return ("The certificate of \(model.serverName) does not match. Type its address.", true) }
        if !adding, model.credentialRefused { return ("\(model.serverName) no longer accepts this phone. Type its address.", true) }
        return ("Type an https:// address", false)
    }

    private func submit() {
        // Return keeps the keyboard up: the next thing typed goes in the same field.
        focused = true
        if codeFor != nil {
            pair(draft)
            return
        }
        // A host being paired again already holds its address.
        let others = servers.servers.filter { $0 !== model }.compactMap(\.saved)
        do {
            let url = try TypedAddress.read(draft, among: others)
            Log.info("add host: \(url.absoluteString)")
            if HostRoute.of(url) == .tailnet {
                reaching = url
                model.pair(tailnet: url)
                submitted = true
                return
            }
            draft = ""
            codeFor = url
        } catch {
            Log.info("add host refused: \(error.localizedDescription)")
            problem = error.localizedDescription
        }
    }

    private func pair(_ code: String) {
        guard !code.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
            problem = "Paste the pairing code first"
            return
        }
        problem = model.pair(json: code, at: codeFor)
        submitted = problem == nil
    }

    private func back() {
        if adding { servers.cancelAdding() }
        draft = codeFor?.absoluteString ?? draft
        codeFor = nil
        reaching = nil
        problem = nil
        submitted = false
    }
}

/// A camera preview that reports the first QR code it reads.
struct QRScanner: UIViewControllerRepresentable {
    let onCode: (String) -> Void

    func makeUIViewController(context: Context) -> ScannerController {
        let controller = ScannerController()
        controller.onCode = onCode
        return controller
    }

    func updateUIViewController(_ controller: ScannerController, context: Context) {}
}

final class ScannerController: UIViewController, @preconcurrency AVCaptureMetadataOutputObjectsDelegate {
    var onCode: ((String) -> Void)?
    private let session = AVCaptureSession()
    private var done = false

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = .black
        switch AVCaptureDevice.authorizationStatus(for: .video) {
        case .authorized: configure()
        case .notDetermined:
            AVCaptureDevice.requestAccess(for: .video) { ok in
                DispatchQueue.main.async { if ok { self.configure() } else { self.say("Camera access is off. Paste the code instead.") } }
            }
        default: say("Camera access is off. Paste the code instead.")
        }
    }

    private func configure() {
        guard let device = AVCaptureDevice.default(for: .video), let input = try? AVCaptureDeviceInput(device: device),
              session.canAddInput(input) else { return say("No camera here. Paste the code instead.") }
        session.addInput(input)
        let output = AVCaptureMetadataOutput()
        guard session.canAddOutput(output) else { return }
        session.addOutput(output)
        output.setMetadataObjectsDelegate(self, queue: .main)
        output.metadataObjectTypes = [.qr]
        let preview = AVCaptureVideoPreviewLayer(session: session)
        preview.frame = view.bounds
        preview.videoGravity = .resizeAspectFill
        view.layer.addSublayer(preview)
        nonisolated(unsafe) let s = session; DispatchQueue.global().async { s.startRunning() }
    }

    override func viewDidLayoutSubviews() {
        super.viewDidLayoutSubviews()
        view.layer.sublayers?.forEach { $0.frame = view.bounds }
    }

    override func viewWillDisappear(_ animated: Bool) {
        super.viewWillDisappear(animated)
        nonisolated(unsafe) let s = session; DispatchQueue.global().async { s.stopRunning() }
    }

    private func say(_ text: String) {
        let label = UILabel()
        label.text = text
        label.textColor = .white
        label.numberOfLines = 0
        label.textAlignment = .center
        label.frame = view.bounds.insetBy(dx: 24, dy: 0)
        label.autoresizingMask = [.flexibleWidth, .flexibleHeight]
        view.addSubview(label)
    }

    func metadataOutput(_ output: AVCaptureMetadataOutput, didOutput objects: [AVMetadataObject], from connection: AVCaptureConnection) {
        guard !done, let code = (objects.first as? AVMetadataMachineReadableCodeObject)?.stringValue else { return }
        done = true
        onCode?(code)
    }
}
