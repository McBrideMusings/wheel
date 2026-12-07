import Foundation
import Security
import WheelKit

/// Every wheeld this phone reaches, in the order home lists them, kept in the Keychain as one JSON
/// list of hosts, each a label and its addresses with this device's credential (ADR-0057, ADR-0062).
enum PairingStore {
    private static func query(_ account: String) -> [String: Any] { [
        kSecClass as String: kSecClassGenericPassword,
        kSecAttrService as String: "com.piercemakes.wheel.phone",
        kSecAttrAccount as String: account,
    ] }

    private static let listAccount = "hosts"

    static func all() -> [SavedHost] {
        read(listAccount) ?? []
    }

    /// Keep `pairing`'s address on the host it reaches, or as a new host; returns the host kept.
    static func keep(_ pairing: Pairing) -> (OSStatus, SavedHost?) {
        let list = all().keeping(pairing)
        let kept = list.first { $0.isSame(as: SavedHost(pairing)) }
        return (write(list), kept)
    }

    /// Keep `host` in place of the entry for the same wheeld.
    @discardableResult
    static func keep(_ host: SavedHost) -> OSStatus {
        write(all().keeping(host))
    }

    /// Keep every host in `order`'s order, the order home lists them in.
    @discardableResult
    static func order(_ order: [SavedHost]) -> OSStatus {
        write(all().ordered(like: order))
    }

    /// Forget `host`.
    @discardableResult
    static func remove(_ host: SavedHost) -> OSStatus {
        write(all().filter { !$0.isSame(as: host) })
    }

    private static func read<T: Decodable>(_ account: String) -> T? {
        var q = query(account)
        q[kSecReturnData as String] = true
        q[kSecMatchLimit as String] = kSecMatchLimitOne
        var out: CFTypeRef?
        guard SecItemCopyMatching(q as CFDictionary, &out) == errSecSuccess, let data = out as? Data else { return nil }
        return try? JSONDecoder().decode(T.self, from: data)
    }

    private static func write(_ list: [SavedHost]) -> OSStatus {
        guard let data = try? JSONEncoder().encode(list) else { return errSecParam }
        SecItemDelete(query(listAccount) as CFDictionary)
        var q = query(listAccount)
        q[kSecValueData as String] = data
        q[kSecAttrAccessible as String] = kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly
        return SecItemAdd(q as CFDictionary, nil)
    }
}
