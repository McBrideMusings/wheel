import Foundation

/// How a client reaches a wheeld at an address (ADR-0062).
public enum HostRoute: String, Codable, Sendable {
    /// `ssh://[user@]host[:port]`: the Mac app and the CLI only.
    case ssh
    /// `https://<node>.<tailnet>.ts.net`: wheeld's own tailnet node.
    case tailnet
    /// Any other `https://` or `wss://`: the remote listener and this device's credential.
    case https

    /// The route `url` takes, or nil for a scheme no route reads.
    public static func of(_ url: URL) -> HostRoute? {
        let host = (url.host() ?? "").lowercased()
        switch url.scheme?.lowercased() {
        case "ssh": return .ssh
        case "https", "wss": return host.hasSuffix(".ts.net") || host.hasSuffix(".ts.net.") ? .tailnet : .https
        default: return nil
        }
    }

    /// The routes this app dials: ssh is the Mac's and the CLI's alone.
    public var dialable: Bool { self != .ssh }
}

/// One way to reach a host.
public struct HostAddress: Codable, Sendable, Equatable {
    public var route: HostRoute
    public var url: URL
    /// This device's credential at this route's listener (a pairing code's one-time token until it is spent).
    public var token: String?
    /// Plain https only: SHA-256 of the certificate pinned when it paired, lowercase hex.
    public var certSha256: String?

    private enum CodingKeys: String, CodingKey {
        case route, url, token
        case certSha256 = "cert_sha256"
    }

    public init(route: HostRoute, url: URL, token: String? = nil, certSha256: String? = nil) {
        self.route = route
        self.url = url
        self.token = token
        self.certSha256 = certSha256
    }

    /// What the connection pins and presents here: plain https pins its certificate, a tailnet node
    /// none; nil at an ssh address or one with no credential.
    public func pairing(server: String?) -> Pairing? {
        switch route {
        case .ssh: return nil
        case .tailnet:
            guard let token else { return nil }
            return Pairing(url: url, token: token, certSha256: nil, server: server)
        case .https:
            guard let token, let certSha256 else { return nil }
            return Pairing(url: url, token: token, certSha256: certSha256, server: server)
        }
    }
}

extension HostAddress {
    /// The address a pairing reached: a tailnet node when it pins no certificate, else plain https.
    public init(_ pairing: Pairing) {
        self.init(route: pairing.certSha256 == nil ? .tailnet : .https, url: pairing.url, token: pairing.token,
                  certSha256: pairing.certSha256)
    }
}

/// One saved remote wheeld: a label and the addresses that reach it, tried in order from the one
/// that answered last (ADR-0062). The Mac app and the CLI keep the same shape.
public struct SavedHost: Codable, Sendable, Equatable {
    /// `status.host.id` once the wheeld has said it.
    public var server: String?
    /// What the phone calls it until the wheeld names itself: the first address's host.
    public var label: String
    public var addresses: [HostAddress]
    /// The url of the address that answered last.
    public var answered: URL?

    public init(server: String?, label: String, addresses: [HostAddress], answered: URL? = nil) {
        self.server = server
        self.label = label
        self.addresses = addresses
        self.answered = answered
    }

    /// A host reached at a pairing's address.
    public init(_ pairing: Pairing) {
        self.init(server: pairing.server, label: pairing.url.host() ?? pairing.url.absoluteString,
                  addresses: [HostAddress(pairing)], answered: pairing.url)
    }

    /// What the phone keys this host's saved view and pins by: its id, else its first address.
    public var key: String { server ?? addresses.first?.url.absoluteString ?? label }

    /// The addresses in the order to try them: the one that answered last, then the rest as listed.
    public var order: [HostAddress] {
        guard let i = addresses.firstIndex(where: { $0.url == answered }) else { return addresses }
        return [addresses[i]] + addresses.enumerated().filter { $0.offset != i }.map(\.element)
    }

    /// The address to dial after `current` failed: the next dialable one in `order`, wrapping; the
    /// first dialable one when `current` is nil or no longer listed.
    public func next(after current: URL?) -> HostAddress? {
        let dialable = order.filter { $0.route.dialable }
        guard let current, let i = dialable.firstIndex(where: { $0.url == current }) else { return dialable.first }
        return dialable[(i + 1) % dialable.count]
    }

    /// The same host with `pairing`'s address as the one that answered. One wheeld's listener has one
    /// certificate and this device's newest credential there, so every address on the same route
    /// takes its pin and token (the remote listener's credential never opens the tailnet node, nor
    /// the reverse); the one at its url is replaced, or added last.
    public func keeping(_ pairing: Pairing) -> SavedHost {
        var host = self
        let address = HostAddress(pairing)
        for i in host.addresses.indices where host.addresses[i].route == address.route {
            host.addresses[i].token = pairing.token
            host.addresses[i].certSha256 = pairing.certSha256
        }
        if let i = host.addresses.firstIndex(where: { $0.url == pairing.url }) {
            host.addresses[i] = address
        } else {
            host.addresses.append(address)
        }
        host.server = pairing.server ?? host.server
        host.answered = pairing.url
        return host
    }

    /// The id a client routes this wheeld by: the one kept when it paired, whatever its status
    /// reports since; `reported` (`status.host.id`) only where none was kept.
    public static func serverId(saved: SavedHost?, pairing: Pairing?, reported: String?) -> String? {
        saved?.server ?? pairing?.server ?? reported.flatMap { $0.isEmpty ? nil : $0 }
    }

    /// Whether `other` is this wheeld: the same server id, else, while either has none, a shared address.
    public func isSame(as other: SavedHost) -> Bool {
        if let id = server, let theirs = other.server { return id == theirs }
        return addresses.contains { mine in other.addresses.contains { $0.url == mine.url } }
    }
}

extension Array where Element == SavedHost {
    /// The list with `host` kept: it takes the place of the entry for the same wheeld, so pairing a
    /// server again never lists it twice; a new wheeld goes last.
    public func keeping(_ host: SavedHost) -> [SavedHost] {
        var list = self
        if let i = list.firstIndex(where: { $0.isSame(as: host) }) {
            list[i] = host
            list.removeAll { $0 != host && $0.isSame(as: host) }
        } else {
            list.append(host)
        }
        return list
    }

    /// The list with `pairing`'s address kept on the host it reaches (its other addresses stay), or
    /// on a new host last.
    public func keeping(_ pairing: Pairing) -> [SavedHost] {
        let fresh = SavedHost(pairing)
        return keeping(first { $0.isSame(as: fresh) }?.keeping(pairing) ?? fresh)
    }

    /// The list in `order`'s order of wheelds; a host `order` does not name keeps its place after them.
    public func ordered(like order: [SavedHost]) -> [SavedHost] {
        let rank = { (host: SavedHost) in order.firstIndex { $0.isSame(as: host) } ?? order.count }
        return enumerated()
            .sorted { (rank($0.element), $0.offset) < (rank($1.element), $1.offset) }
            .map(\.element)
    }
}
