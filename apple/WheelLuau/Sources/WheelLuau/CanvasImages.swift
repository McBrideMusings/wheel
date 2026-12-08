import CryptoKit
import Foundation
import WheelKit

/// A Canvas image's pixels, held as bytes.
public final class CanvasImage: @unchecked Sendable {
    public let bytes: Data
    init(_ bytes: Data) { self.bytes = bytes }
}

/// A buffer in a view tree (a Canvas image's pixels), held as bytes beside the tree, never as text inside it: the tree names it
/// `{ "image": <SHA-256 of the bytes, hex> }`, and the renderer reads the bytes here by that key. The registry holds each image
/// weakly; a view node whose properties name an image holds it, so the bytes live as long as a node draws them, and the runtime
/// holds what it just converted until the tree takes it. `wheel_luau::images` is the Mac's copy.
public enum CanvasImages {
    private static let lock = NSLock()
    nonisolated(unsafe) private static let table = NSMapTable<NSString, CanvasImage>.strongToWeakObjects()

    /// The key of `bytes`: their SHA-256 in lowercase hex.
    public static func key(of bytes: Data) -> String {
        SHA256.hash(data: bytes).map { String(format: "%02x", $0) }.joined()
    }

    /// Keep `bytes` under their key and return both; the same bytes already held are shared.
    public static func put(_ bytes: Data) -> (key: String, image: CanvasImage) {
        let key = key(of: bytes)
        lock.lock(); defer { lock.unlock() }
        if let held = table.object(forKey: key as NSString) { return (key, held) }
        let image = CanvasImage(bytes)
        table.setObject(image, forKey: key as NSString)
        return (key, image)
    }

    /// The bytes under `key`, while something holds them.
    public static func image(_ key: String) -> CanvasImage? {
        lock.lock(); defer { lock.unlock() }
        return table.object(forKey: key as NSString)
    }

    /// The key a `drawImage` argument names: `{ "image": <key> }`.
    public static func key(in value: JSONValue) -> String? {
        guard case let .object(o) = value, o.count == 1, case let .string(key)? = o["image"] else { return nil }
        return key
    }

    /// Every image `values` name anywhere inside them, held: what a view node keeps for its properties.
    public static func held(in values: some Sequence<JSONValue>) -> [CanvasImage] {
        var out: [CanvasImage] = []
        func walk(_ v: JSONValue) {
            if let key = key(in: v), let image = image(key) { out.append(image); return }
            switch v {
            case let .array(a): a.forEach(walk)
            case let .object(o): o.values.forEach(walk)
            default: break
            }
        }
        values.forEach(walk)
        return out
    }
}
