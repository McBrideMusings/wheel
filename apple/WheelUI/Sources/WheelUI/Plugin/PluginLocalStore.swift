import Foundation
import WheelKit

/// A plugin pane's device-local store: what `wheel.local.put` saves stays on this device and never reaches wheeld, so
/// a second device showing the same pane keeps its own. A value is keyed by the server, the plugin, the pane and the
/// script's key, and lives in one JSON file.
@MainActor
public final class PluginLocalStore {
    /// The feed and actions a pane's `reads` and `actions` need not list: this device answers them, wheeld never sees them.
    public static let feed = "wheel.local"
    public static let put = "wheel.local.put"
    public static let delete = "wheel.local.delete"

    private let url: URL?
    private let lock = NSLock()
    private var values: [String: JSONValue]

    /// `url` nil keeps the values in memory only.
    public init(url: URL?) {
        self.url = url
        if let url, let data = try? Data(contentsOf: url), let saved = (try? JSONSerialization.jsonObject(with: data)) as? [String: Any] {
            values = saved.mapValues { PluginPane.jsonValue($0) }
        } else {
            values = [:]
        }
    }

    /// The app's store, in Application Support.
    public static func standard() -> PluginLocalStore {
        let dir = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask).first
        return PluginLocalStore(url: dir?.appendingPathComponent("plugin-local-store.json"))
    }

    private func name(_ server: String, _ plugin: String, _ pane: String) -> String { "\(server)\u{1f}\(plugin)\u{1f}\(pane)\u{1f}" }

    public func get(server: String, plugin: String, pane: String, key: String) -> JSONValue? {
        lock.withLock { values[name(server, plugin, pane) + key] }
    }

    public func put(server: String, plugin: String, pane: String, key: String, value: JSONValue) {
        lock.withLock {
            values[name(server, plugin, pane) + key] = value
            save()
        }
    }

    /// Whether `key` held a value.
    @discardableResult
    public func delete(server: String, plugin: String, pane: String, key: String) -> Bool {
        lock.withLock {
            let had = values.removeValue(forKey: name(server, plugin, pane) + key) != nil
            if had { save() }
            return had
        }
    }

    /// Every value of a pane that is gone.
    public func forget(server: String, plugin: String, pane: String) {
        lock.withLock {
            let prefix = name(server, plugin, pane)
            let before = values.count
            values = values.filter { !$0.key.hasPrefix(prefix) }
            if values.count != before { save() }
        }
    }

    /// Called with the lock held.
    private func save() {
        guard let url, let data = try? JSONSerialization.data(withJSONObject: values.mapValues { $0.foundation }) else { return }
        try? FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
        try? data.write(to: url, options: .atomic)
    }
}
