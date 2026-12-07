import Foundation
import Network
import Security

/// The Mac answered over TLS with the pinned certificate and then ended the connection before the
/// WebSocket upgrade finished. That is how a refusal looks (wheeld answers 401, or 429 after five
/// wrong tokens), but a dropped connection looks the same, so `DaemonClient` waits for a second one.
public struct HandshakeRefused: Error, LocalizedError {
    public let underlying: Error
    public init(underlying: Error) { self.underlying = underlying }
    public var errorDescription: String? { "The Mac refused the connection (\(underlying.localizedDescription))" }
}

/// A WebSocket to the paired Mac through Network.framework, trusting exactly the certificate the
/// pairing names. URLSession's `wss://` is subject to App Transport Security, which refuses any
/// non-loopback address with a self-signed certificate (reported as -1200); a Network.framework
/// connection is not, and its verify block makes the fingerprint comparison the whole trust check.
public final class PinnedWebSocket: DaemonSocket, @unchecked Sendable {
    private let url: URL
    private let pairing: Pairing
    private let onMismatch: @Sendable () -> Void
    private let queue = DispatchQueue(label: "wheel.pinned-websocket")
    private var connection: NWConnection?
    private var failure: Error?
    /// The Mac's certificate matched the pin, so something answered; with the upgrade never
    /// completing, that something refused it.
    private var pinned = false
    /// A frame has arrived, which only an upgraded socket delivers.
    private var upgraded = false
    private var pendingReceive: (@Sendable (Result<URLSessionWebSocketTask.Message, Error>) -> Void)?
    private var size = 1 << 20
    /// Counting the bytes since the last `traffic` call.
    private var report: NWConnection.PendingDataTransferReport?

    public init(url: URL, pairing: Pairing, onMismatch: @escaping @Sendable () -> Void) {
        self.url = url
        self.pairing = pairing
        self.onMismatch = onMismatch
    }

    public var maximumMessageSize: Int {
        get { queue.sync { size } }
        set { queue.sync { size = newValue } }
    }

    public func resume() {
        queue.async { [self] in
            guard failure == nil else { return }
            let tls = NWProtocolTLS.Options()
            let pairing = pairing
            let mismatch = onMismatch
            sec_protocol_options_set_verify_block(tls.securityProtocolOptions, { _, trust, complete in
                let ref = sec_trust_copy_ref(trust).takeRetainedValue()
                let leaf = (SecTrustCopyCertificateChain(ref) as? [SecCertificate])?.first
                let pinned = leaf.map { pairing.pins(certificate: SecCertificateCopyData($0) as Data) } ?? false
                if !pinned { mismatch() }
                if pinned { self.pinned = true }
                complete(pinned)
            }, queue)
            let parameters = NWParameters(tls: tls)
            let socket = NWProtocolWebSocket.Options()
            socket.maximumMessageSize = size
            socket.autoReplyPing = true
            parameters.defaultProtocolStack.applicationProtocols.insert(socket, at: 0)
            let connection = NWConnection(to: .url(url), using: parameters)
            self.connection = connection
            connection.stateUpdateHandler = { [weak self] state in
                switch state {
                case let .failed(error): self?.fail(error)
                case let .waiting(error): self?.waiting(error)
                default: break
                }
            }
            connection.start(queue: queue)
        }
    }

    public func send(_ message: URLSessionWebSocketTask.Message, completionHandler: @escaping @Sendable (Error?) -> Void) {
        queue.async { [self] in
            guard failure == nil, let connection else { completionHandler(URLError(.networkConnectionLost)); return }
            let opcode: NWProtocolWebSocket.Opcode
            let payload: Data
            switch message {
            case let .string(text): (opcode, payload) = (.text, Data(text.utf8))
            case let .data(data): (opcode, payload) = (.binary, data)
            @unknown default: completionHandler(URLError(.cannotParseResponse)); return
            }
            let context = NWConnection.ContentContext(identifier: "wheel", metadata: [NWProtocolWebSocket.Metadata(opcode: opcode)])
            connection.send(content: payload, contentContext: context, isComplete: true, completion: .contentProcessed(completionHandler))
        }
    }

    public func receive(completionHandler: @escaping @Sendable (Result<URLSessionWebSocketTask.Message, Error>) -> Void) {
        queue.async { [self] in
            if let failure { completionHandler(.failure(failure)); return }
            guard let connection else { completionHandler(.failure(URLError(.networkConnectionLost))); return }
            pendingReceive = completionHandler
            let queue = queue
            connection.receiveMessage { data, context, _, error in
                queue.async { self.delivered(data, context, error) }
            }
        }
    }

    public func cancel(with closeCode: URLSessionWebSocketTask.CloseCode, reason: Data?) {
        queue.async { [self] in
            failure = URLError(.cancelled)
            connection?.cancel()
            connection = nil
            pendingReceive = nil
        }
    }

    public func ping(_ pong: @escaping @Sendable () -> Void) {
        queue.async { [self] in
            guard failure == nil, let connection else { return }
            let metadata = NWProtocolWebSocket.Metadata(opcode: .ping)
            metadata.setPongHandler(queue) { error in if error == nil { pong() } }
            let context = NWConnection.ContentContext(identifier: "wheel-ping", metadata: [metadata])
            connection.send(content: Data("wheel".utf8), contentContext: context, isComplete: true, completion: .idempotent)
        }
    }

    public func traffic(_ done: @escaping @Sendable (_ received: Int, _ sent: Int) -> Void) {
        queue.async { [self] in
            guard let connection, connection.state == .ready else { done(0, 0); return }
            let last = report
            report = connection.startDataTransferReport()
            guard let last else { done(0, 0); return }
            last.collect(queue: queue) { report in
                let path = report.aggregatePathReport
                done(Int(path.receivedTransportByteCount),
                     max(0, Int(path.sentTransportByteCount) - Int(path.retransmittedTransportByteCount)))
            }
        }
    }

    private func delivered(_ data: Data?, _ context: NWConnection.ContentContext?, _ error: NWError?) {
        guard let done = pendingReceive else { return }
        pendingReceive = nil
        if let error {
            done(.failure(pinned && !upgraded ? HandshakeRefused(underlying: error) : error))
            return
        }
        upgraded = true
        let metadata = context?.protocolMetadata(definition: NWProtocolWebSocket.definition) as? NWProtocolWebSocket.Metadata
        switch metadata?.opcode {
        case .text: done(.success(.string(String(decoding: data ?? Data(), as: UTF8.self))))
        case .binary: done(.success(.data(data ?? Data())))
        // `ping`'s answer and wheeld's own pings are not messages: wait for the next one.
        case .ping, .pong: receive(completionHandler: done)
        default: done(.failure(URLError(.networkConnectionLost)))
        }
    }

    /// A connection waits while the network is down or the Local Network prompt is open, and
    /// recovers on its own; one still waiting after ten seconds counts as unreachable.
    private func waiting(_ error: NWError) {
        queue.asyncAfter(deadline: .now() + 10) { [weak self] in
            guard let self, failure == nil, connection?.state != .ready else { return }
            fail(error)
        }
    }

    private func fail(_ error: NWError) {
        guard failure == nil else { return }
        let error: Error = pinned && !upgraded ? HandshakeRefused(underlying: error) : error
        failure = error
        connection?.cancel()
        connection = nil
        if let done = pendingReceive {
            pendingReceive = nil
            done(.failure(error))
        }
    }
}
