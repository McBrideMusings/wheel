import Foundation

/// Images in a reply: a Markdown image, or a line that is only a path or URL of an image file,
/// is drawn in the transcript when `chat.images.inline` is on, and stays a link when it is off. A
/// web image draws only after a click on its placeholder.
public enum ChatImages {
    /// The video types a reply may show, drawn as their first frame and played on a tap.
    public static let videoExtensions: Set<String> = ["mp4", "m4v", "mov"]
    /// The file types a reply may show.
    public static let extensions: Set<String> = videoExtensions.union(["png", "jpg", "jpeg", "gif", "webp"])

    /// Whether `target` names a video by its extension.
    public static func isVideoTarget(_ target: String) -> Bool {
        ending(target).map(videoExtensions.contains) ?? false
    }

    /// Whether `target` names a picture or video file by its extension, ignoring a query or fragment.
    public static func isImageTarget(_ target: String) -> Bool {
        ending(target).map(extensions.contains) ?? false
    }

    private static func ending(_ target: String) -> String? {
        var path = target
        // Only a web address has a query or fragment; a file's own name may hold `#` or `?`.
        if isRemote(path), let cut = path.firstIndex(where: { $0 == "?" || $0 == "#" }) { path = String(path[..<cut]) }
        guard let dot = path.lastIndex(of: "."), path[path.index(after: dot)...].allSatisfy({ $0.isLetter || $0.isNumber }) else { return nil }
        return path[path.index(after: dot)...].lowercased()
    }

    /// Whether `word` is a bare path or URL that can stand alone as an image: absolute, `~/`,
    /// `./` or a web address, with no space, ending in an image extension.
    static func isBareImage(_ word: String) -> Bool {
        guard !word.isEmpty, !word.contains(where: \.isWhitespace), isImageTarget(word) else { return false }
        return word.hasPrefix("/") || word.hasPrefix("~/") || word.hasPrefix("./")
            || word.hasPrefix("http://") || word.hasPrefix("https://")
    }

    /// The local image files a message of the person's names, one per line that is only a path in
    /// backticks or bare: what the composer writes for an attached file. Web addresses are left
    /// out, since nothing the person typed is fetched.
    public static func attachedPaths(in message: String) -> [String] {
        attachedLines(in: message).map(\.path)
    }

    /// The lines of `message` that name an attached image, by line index and path. Lines inside
    /// fenced code are left alone, as `rewritten` leaves them.
    private static func attachedLines(in message: String) -> [(index: Int, path: String)] {
        var fence: (char: Character, length: Int)?
        var found: [(index: Int, path: String)] = []
        for (index, line) in message.split(separator: "\n", omittingEmptySubsequences: false).enumerated() {
            let trimmed = line.drop(while: { $0 == " " })
            if let open = fence {
                let run = trimmed.prefix(while: { $0 == open.char }).count
                if run >= open.length, trimmed.dropFirst(run).allSatisfy({ $0 == " " }) { fence = nil }
                continue
            }
            if let c = trimmed.first, c == "`" || c == "~" {
                let run = trimmed.prefix(while: { $0 == c }).count
                if run >= 3 {
                    fence = (c, run)
                    continue
                }
            }
            var word = line.trimmingCharacters(in: .whitespaces)
            // The composer wraps each path in backticks, so a path in them may hold spaces.
            let quoted = word.count > 2 && word.hasPrefix("`") && word.hasSuffix("`")
            if quoted { word = String(word.dropFirst().dropLast()) }
            if isRemote(word) { continue }
            let named = quoted ? isImageTarget(word) && (word.hasPrefix("/") || word.hasPrefix("~/")) : isBareImage(word)
            if named { found.append((index, word)) }
        }
        return found
    }

    /// `message` without the lines `attachedPaths` found, which the images stand for.
    public static func withoutAttachedImages(_ message: String) -> String {
        let drawn = Set(attachedLines(in: message).map(\.index))
        guard !drawn.isEmpty else { return message }
        return message.split(separator: "\n", omittingEmptySubsequences: false).enumerated()
            .filter { !drawn.contains($0.offset) }
            .map(\.element)
            .joined(separator: "\n")
            .trimmingCharacters(in: .whitespacesAndNewlines)
    }

    /// `path` written so Markdown image syntax holds it: every character a URL path or Markdown
    /// destination reads specially is percent-encoded, so `100%.png` and `a#b.png` name those files.
    public static func markdownImage(path: String) -> String {
        var allowed = CharacterSet.urlPathAllowed
        allowed.remove(charactersIn: "()[]")
        return "![](\(path.addingPercentEncoding(withAllowedCharacters: allowed) ?? path))"
    }

    /// Whether `target` is a web address, which is not fetched until the person clicks it.
    public static func isRemote(_ target: String) -> Bool {
        target.hasPrefix("http://") || target.hasPrefix("https://")
    }

    /// The host of a web image's address, for the placeholder that stands in for it.
    public static func host(of target: String) -> String {
        URL(string: target)?.host ?? target
    }

    /// `markdown` with every image written as Markdown image syntax (or, with `inline` off, as a
    /// link): a line that is only a bare image path or URL becomes `![](it)`; `![alt](it)` becomes
    /// `[alt](it)` when images are off. Fenced code and inline code are left alone. Every web
    /// image stays an image; use `rewritten` to hold the ones nobody has clicked back.
    public static func rewrite(_ markdown: String, inline: Bool) -> String {
        rewritten(markdown, inline: inline, loaded: { _ in true }).markdown
    }

    /// The rewritten text, and the web images in it that `loaded` has not released: each of those
    /// is a link that reads "Load image from <host>" in place of the image, so nothing is fetched
    /// until a click.
    public static func rewritten(_ markdown: String, inline: Bool, loaded: (String) -> Bool)
        -> (markdown: String, pending: [String]) {
        var fence: (char: Character, length: Int)?
        var out: [String] = []
        var pending: [String] = []
        for line in markdown.split(separator: "\n", omittingEmptySubsequences: false) {
            let text = String(line)
            let trimmed = text.drop(while: { $0 == " " })
            if let open = fence {
                out.append(text)
                let run = trimmed.prefix(while: { $0 == open.char }).count
                if run >= open.length, trimmed.dropFirst(run).allSatisfy({ $0 == " " }) { fence = nil }
                continue
            }
            if let c = trimmed.first, c == "`" || c == "~" {
                let run = trimmed.prefix(while: { $0 == c }).count
                if run >= 3 {
                    fence = (c, run)
                    out.append(text)
                    continue
                }
            }
            let bare = text.trimmingCharacters(in: .whitespaces)
            let source = inline && isBareImage(bare) ? "![](\(bare))" : text
            out.append(mapImages(source) { alt, target in
                if !inline {
                    // A picture path line arrives percent-encoded; the file link takes the file's own name.
                    let path = isRemote(target) ? target : target.removingPercentEncoding ?? target
                    let address = isRemote(target) ? target : ChatLinkAction.url(file: path, line: nil)
                    return "[\(alt.isEmpty ? path : alt)](\(address))"
                }
                guard isRemote(target), !loaded(target) else { return nil }
                pending.append(target)
                let name = alt.filter { $0 != "[" && $0 != "]" }
                let kind = isVideoTarget(target) ? "video" : "image"
                let label = name.isEmpty ? "Load \(kind) from \(host(of: target))" : "Load \(kind) \(name) from \(host(of: target))"
                return "[\(label)](\(ChatLinkAction.url(loadImage: target)))"
            })
        }
        return (out.joined(separator: "\n"), pending)
    }

    /// `line` with each `![alt](target)` outside inline code replaced by what `replace` returns
    /// for it, or left alone when that is nil.
    private static func mapImages(_ line: String, _ replace: (_ alt: String, _ target: String) -> String?) -> String {
        let chars = Array(line)
        var out = ""
        var i = 0
        while i < chars.count {
            if chars[i] == "`" {
                var run = 0
                while i + run < chars.count, chars[i + run] == "`" { run += 1 }
                if let close = closeOfCode(chars, from: i + run, run: run) {
                    out += String(chars[i..<(close + run)])
                    i = close + run
                } else {
                    out += String(chars[i..<(i + run)])
                    i += run
                }
            } else if chars[i] == "!", i + 1 < chars.count, chars[i + 1] == "[",
                      let closeAlt = chars[(i + 2)...].firstIndex(of: "]"),
                      closeAlt + 1 < chars.count, chars[closeAlt + 1] == "(",
                      let closeTarget = chars[(closeAlt + 2)...].firstIndex(of: ")") {
                let alt = String(chars[(i + 2)..<closeAlt])
                let target = String(chars[(closeAlt + 2)..<closeTarget])
                out += replace(alt, target) ?? String(chars[i...closeTarget])
                i = closeTarget + 1
            } else {
                out.append(chars[i])
                i += 1
            }
        }
        return out
    }

    private static func closeOfCode(_ chars: [Character], from: Int, run: Int) -> Int? {
        var i = from
        while i < chars.count {
            if chars[i] == "`" {
                var n = 0
                while i + n < chars.count, chars[i + n] == "`" { n += 1 }
                if n == run { return i }
                i += n
            } else {
                i += 1
            }
        }
        return nil
    }
}
