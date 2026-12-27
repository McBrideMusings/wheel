import Foundation
import LogShip
import UIKit

/// The app's log: every line goes to `Documents/phone.log`, which the simulator's container exposes
/// to a check; `ship` lines also go, when the build carries an endpoint, to Loki through LogShip
/// with no wheeld in between, so a phone attached to no wheeld still leaves a record.
enum Log {
    private static let file = LogFile(url: URL.documentsDirectory.appending(path: "phone.log"))

    /// Starts shipping when the bundle's `LogShipEndpoint` (written at build time from the build
    /// environment) or the launch environment's `LOGSHIP_ENDPOINT` names one; otherwise nothing ships.
    static func start() {
        let env = ProcessInfo.processInfo.environment
        let version = Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String ?? "unknown"
        var config: LogShipConfiguration
        if let text = env["LOGSHIP_ENDPOINT"], let url = URL(string: text) {
            config = LogShipConfiguration(endpoint: url, app: "wheel-phone", build: version)
        } else if let bundled = LogShipConfiguration.fromBundle() {
            config = bundled
        } else {
            return
        }
        config.app = env["LOGSHIP_APP"] ?? "wheel-phone"
        config.build = version
        config.device = env["LOGSHIP_DEVICE"] ?? (UIDevice.current.userInterfaceIdiom == .pad ? "ipad" : "iphone")
        // The unified log carries the system's and libraries' lines; this app's record is what it writes here.
        config.captureOSLog = false
        LogShip.shared.start(config)
    }

    /// A line for the file only: most lines name a space, an agent, a path or text the person typed.
    static func info(_ line: String) {
        file.write(line)
    }

    /// A line for the file and for Loki: connections, requests and counts, never a name, a path or
    /// typed text. Every address in it is replaced first.
    static func ship(_ line: String) {
        file.write(line)
        LogShip.shared.log(.info, LogFile.redactingURLs(line), subsystem: "app")
    }

    /// For a check: `<n>:<tag>` (the debug builds' `WHEEL_LOG_MARKS`) writes n numbered lines
    /// carrying the tag, so the check can find each one in Loki.
    static func writeMarks(_ spec: String) {
        guard let colon = spec.firstIndex(of: ":"), let n = Int(spec[..<colon]), n > 0 else { return }
        for i in 1...n { ship("log mark \(i) of \(n) \(spec[spec.index(after: colon)...])") }
    }
}

/// Timestamped lines in one file; past `cap` bytes it rolls to `<file>.1`. Every file operation
/// runs on one serial queue, off the caller's thread.
final class LogFile: @unchecked Sendable {
    private let url: URL
    private let cap: UInt64
    private let io = DispatchQueue(label: "wheel.phonelog", qos: .utility)

    nonisolated(unsafe) private static let stamp: ISO8601DateFormatter = {
        let f = ISO8601DateFormatter()
        f.formatOptions = [.withInternetDateTime, .withFractionalSeconds]
        return f
    }()

    init(url: URL, cap: UInt64 = 10 << 20) {
        self.url = url
        self.cap = cap
        try? FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
    }

    func write(_ message: String, at date: Date = Date()) {
        let data = Data("\(Self.stamp.string(from: date)) \(message)\n".utf8)
        io.async { [self] in
            let size = (try? FileManager.default.attributesOfItem(atPath: url.path)[.size] as? UInt64) ?? 0
            if size + UInt64(data.count) > cap {
                let rolled = url.appendingPathExtension("1")
                try? FileManager.default.removeItem(at: rolled)
                try? FileManager.default.moveItem(at: url, to: rolled)
            }
            if let handle = try? FileHandle(forWritingTo: url) {
                defer { try? handle.close() }
                _ = try? handle.seekToEnd()
                try? handle.write(contentsOf: data)
            } else {
                try? data.write(to: url)
            }
        }
    }

    nonisolated(unsafe) private static let urlPattern = try? NSRegularExpression(pattern: #"[A-Za-z][A-Za-z0-9+.-]*://[^\s"'<>]+"#)

    /// `message` with every URL in it replaced by `<url>`, as the Mac app does: an address can carry
    /// a credential or a host name, and the line leaves the device.
    static func redactingURLs(_ message: String) -> String {
        guard let pattern = urlPattern else { return message }
        return pattern.stringByReplacingMatches(in: message, range: NSRange(message.startIndex..., in: message), withTemplate: "<url>")
    }
}

#if DEBUG
/// For UI tests: each Darwin notification `wheel.debug.first-responder` logs the class that holds the keyboard.
@MainActor enum FirstResponderLog {
    static func watch() {
        CFNotificationCenterAddObserver(CFNotificationCenterGetDarwinNotifyCenter(), nil, { _, _, _, _, _ in
            Task { @MainActor in
                if !UIApplication.shared.sendAction(#selector(UIResponder.logAsFirstResponder), to: nil, from: nil, for: nil) {
                    Log.info("first responder: none")
                }
            }
        }, "wheel.debug.first-responder" as CFString, nil, .deliverImmediately)
    }
}

private extension UIResponder {
    @objc func logAsFirstResponder() { Log.info("first responder: \(type(of: self))") }
}

/// For UI tests: each Darwin notification `wheel.debug.pasteboard.<picture|mixed|text>` puts that content on the
/// pasteboard and answers `wheel.debug.pasteboard.set`. Pasting the app's own content raises no paste banner,
/// which would hold the hardware keyboard.
@MainActor enum TestPasteboard {
    private static let prefix = "wheel.debug.pasteboard."

    static func watch() {
        for content in ["picture", "mixed", "text"] {
            CFNotificationCenterAddObserver(CFNotificationCenterGetDarwinNotifyCenter(), nil, { _, _, name, _, _ in
                guard let name = name?.rawValue as String? else { return }
                Task { @MainActor in TestPasteboard.set(name) }
            }, (prefix + content) as CFString, nil, .deliverImmediately)
        }
    }

    private static func set(_ name: String) {
        switch name.dropFirst(prefix.count) {
        case "picture": UIPasteboard.general.image = picture(.systemOrange)
        case "mixed": UIPasteboard.general.items = [["public.png": picture(.systemPink).pngData()!, "public.utf8-plain-text": "and this"]]
        default: UIPasteboard.general.string = "look at these"
        }
        CFNotificationCenterPostNotification(CFNotificationCenterGetDarwinNotifyCenter(),
                                             CFNotificationName((prefix + "set") as CFString), nil, nil, true)
    }

    private static func picture(_ color: UIColor) -> UIImage {
        UIGraphicsImageRenderer(size: CGSize(width: 300, height: 200)).image { context in
            color.setFill()
            context.fill(CGRect(x: 0, y: 0, width: 300, height: 200))
        }
    }
}
#endif
