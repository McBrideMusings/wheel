import Foundation

/// The address typed into Add Remote Host (ADR-0062). The Mac app reads it the same way; the phone
/// dials the plain-https route only.
public enum TypedAddress {
    public enum Invalid: Error, Equatable, LocalizedError {
        case notAnAddress
        case ssh
        case tailnet
        case saved(label: String)

        public var errorDescription: String? {
            switch self {
            case .notAnAddress: "Type an https:// address"
            case .ssh: "Add ssh:// logins on the Mac"
            case .tailnet: "This iPhone cannot reach a tailnet address yet"
            case let .saved(label): "\(label) already has this address"
            }
        }
    }

    /// The https:// or wss:// address in `text`, which asks for a pairing code next; none of `hosts`
    /// may hold it.
    public static func read(_ text: String, among hosts: [SavedHost]) throws -> URL {
        guard let url = URL(string: text.trimmingCharacters(in: .whitespacesAndNewlines)),
              let host = url.host(), !host.isEmpty, let route = HostRoute.of(url) else { throw Invalid.notAnAddress }
        switch route {
        case .ssh: throw Invalid.ssh
        case .tailnet: throw Invalid.tailnet
        case .https: break
        }
        let held = hosts.first { saved in
            saved.addresses.contains {
                $0.route == .https && $0.url.host()?.lowercased() == host.lowercased() && (url.port == nil || $0.url.port == url.port)
            }
        }
        if let held { throw Invalid.saved(label: held.label) }
        return url
    }
}

extension Pairing {
    /// This code dialled at the address the person typed: its host, its port or else the code's, and
    /// `/ws`. The code's certificate pin, not the name, proves the wheeld there printed the code.
    public func dialing(_ typed: URL) -> Pairing {
        var parts = URLComponents()
        parts.scheme = "wss"
        parts.host = typed.host()
        if let host = typed.host(), host.contains(":") { parts.host = "[\(host)]" }
        parts.port = typed.port ?? url.port
        parts.path = "/ws"
        guard let dial = parts.url else { return self }
        return Pairing(url: dial, token: token, certSha256: certSha256, server: server)
    }
}
