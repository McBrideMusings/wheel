import CryptoKit
import Foundation

/// What a pairing code carries, and the Keychain keeps per paired wheeld: where the remote listener is, the token that opens it, and
/// the SHA-256 of the certificate it must present. `RemoteInfo.pairing` builds the JSON. A tailnet node's pairing pins nothing:
/// its certificate comes from Tailscale and gets the system's ordinary checks (ADR-0062).
public struct Pairing: Codable, Sendable, Equatable {
    public let url: URL
    public let token: String
    /// Lowercase hex; nil at a tailnet node.
    public let certSha256: String?
    /// The wheeld's id (`status.host.id`, ADR-0057) once it has said it; nil from a pairing code,
    /// or from a wheeld that predates server ids.
    public var server: String?

    private enum CodingKeys: String, CodingKey {
        case url, token, server
        case certSha256 = "cert_sha256"
    }

    public enum Invalid: Error, Equatable, LocalizedError {
        case notJSON
        case notSecure
        case noToken
        case badFingerprint

        public var errorDescription: String? {
            switch self {
            case .notJSON: "That is not a pairing code."
            case .notSecure: "The address must start with wss://."
            case .noToken: "The pairing code has no token."
            case .badFingerprint: "The pairing code's certificate fingerprint is not 64 hex digits."
            }
        }
    }

    public init(url: URL, token: String, certSha256: String?, server: String? = nil) {
        self.url = url
        self.token = token
        self.certSha256 = certSha256?.lowercased()
        self.server = server
    }

    /// Pairing with the tailnet node at `typed` (`https://<node>.<tailnet>.ts.net`): its `/ws`, where
    /// wheeld names the caller by Tailscale identity and needs no code; nil for any other address.
    public static func tailnet(_ typed: URL) -> Pairing? {
        guard HostRoute.of(typed) == .tailnet, let host = typed.host() else { return nil }
        var parts = URLComponents()
        parts.scheme = "wss"
        parts.host = host
        parts.port = typed.port
        parts.path = "/ws"
        return parts.url.map { Pairing(url: $0, token: "", certSha256: nil) }
    }

    /// Reads the JSON a pairing code or the Mac's Devices tab shows.
    public static func parse(_ text: String) throws -> Pairing {
        guard let data = text.trimmingCharacters(in: .whitespacesAndNewlines).data(using: .utf8),
              let raw = try? JSONDecoder().decode(Pairing.self, from: data) else { throw Invalid.notJSON }
        guard raw.url.scheme == "wss", raw.url.host() != nil else { throw Invalid.notSecure }
        guard !raw.token.isEmpty else { throw Invalid.noToken }
        guard let pin = raw.certSha256, pin.count == 64, pin.allSatisfy({ $0.isASCII && $0.isHexDigit }) else { throw Invalid.badFingerprint }
        return Pairing(url: raw.url, token: raw.token, certSha256: pin, server: raw.server)
    }

    /// Whether `certificate` (DER) is the one this pairing pins; false when it pins none.
    public func pins(certificate: Data) -> Bool {
        certSha256 != nil && Self.fingerprint(of: certificate) == certSha256
    }

    /// Judge the certificate a TLS handshake presents, from a Network.framework verify block running
    /// on `queue`: a pinned pairing takes only its leaf, ignoring name and chain; an unpinned one
    /// (a tailnet node) takes what the system's evaluation, name included, accepts. `onMismatch`
    /// runs when a pinned leaf differs.
    public func verify(_ trust: sec_trust_t, on queue: DispatchQueue, onMismatch: @escaping @Sendable () -> Void,
                       _ complete: @escaping (Bool) -> Void) {
        let ref = sec_trust_copy_ref(trust).takeRetainedValue()
        guard certSha256 != nil else {
            // The evaluation answers on `queue`, the verify block's own, where `complete` belongs.
            nonisolated(unsafe) let complete = complete
            SecTrustEvaluateAsyncWithError(ref, queue) { _, trusted, _ in complete(trusted) }
            return
        }
        let leaf = (SecTrustCopyCertificateChain(ref) as? [SecCertificate])?.first
        let pinned = leaf.map { pins(certificate: SecCertificateCopyData($0) as Data) } ?? false
        if !pinned { onMismatch() }
        complete(pinned)
    }

    public static func fingerprint(of certificate: Data) -> String {
        SHA256.hash(data: certificate).map { String(format: "%02x", $0) }.joined()
    }
}

/// Trusts exactly the certificate a `Pairing` names and nothing else: the Mac's certificate is
/// self-signed, so the system's chain check is replaced by a fingerprint comparison on the leaf.
public final class PinnedSessionDelegate: NSObject, URLSessionTaskDelegate, Sendable {
    private let pairing: Pairing
    private let onMismatch: @Sendable () -> Void

    public init(pairing: Pairing, onMismatch: @escaping @Sendable () -> Void) {
        self.pairing = pairing
        self.onMismatch = onMismatch
    }

    public func urlSession(
        _ session: URLSession,
        didReceive challenge: URLAuthenticationChallenge,
        completionHandler: @escaping @Sendable (URLSession.AuthChallengeDisposition, URLCredential?) -> Void
    ) {
        // An unpinned pairing (a tailnet node) takes the system's own checks.
        guard pairing.certSha256 != nil, challenge.protectionSpace.authenticationMethod == NSURLAuthenticationMethodServerTrust,
              let trust = challenge.protectionSpace.serverTrust else {
            completionHandler(.performDefaultHandling, nil)
            return
        }
        let leaf = (SecTrustCopyCertificateChain(trust) as? [SecCertificate])?.first
        if let leaf, pairing.pins(certificate: SecCertificateCopyData(leaf) as Data) {
            // The pinned certificate is the one trust anchor and no name is checked, so the
            // system's own evaluation agrees with the pin instead of rejecting a self-signed leaf.
            SecTrustSetPolicies(trust, SecPolicyCreateBasicX509())
            SecTrustSetAnchorCertificates(trust, [leaf] as CFArray)
            SecTrustSetAnchorCertificatesOnly(trust, true)
            completionHandler(.useCredential, URLCredential(trust: trust))
        } else {
            onMismatch()
            completionHandler(.cancelAuthenticationChallenge, nil)
        }
    }

    /// A session whose connections pin `pairing`'s certificate.
    public static func session(
        for pairing: Pairing,
        configuration: URLSessionConfiguration = .default,
        onMismatch: @escaping @Sendable () -> Void
    ) -> URLSession {
        URLSession(configuration: configuration, delegate: PinnedSessionDelegate(pairing: pairing, onMismatch: onMismatch), delegateQueue: nil)
    }
}

extension DaemonEndpoint {
    /// A token held as a string, as the Keychain keeps it after pairing.
    public static func token(_ value: String) -> @Sendable () async throws -> String {
        { value }
    }
}

extension Node {
    /// Every pane in reading order: top row first, left to right within a row, by where the split
    /// tree places them. The tree's own order (`panes`) goes down a column before the next one.
    public var readingOrder: [(id: String, kind: PaneKind)] {
        return GridLayout(self, in: CGRect(x: 0, y: 0, width: 1000, height: 1000)).panes
            .sorted { ($0.frame.minY.rounded(), $0.frame.minX) < ($1.frame.minY.rounded(), $1.frame.minX) }
            .map { ($0.id, $0.kind) }
    }
}
