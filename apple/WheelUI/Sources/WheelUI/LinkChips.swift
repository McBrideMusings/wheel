import LinkPresentation
import Observation
import SwiftUI
import UniformTypeIdentifiers
import WheelKit
#if os(iOS)
import UIKit
#endif

/// A key a hardware keyboard sends the composer.
enum ComposerKey { case up, down, tab, escape, enter, shiftEnter, controlEnter, commandEnter }

/// Each link's page title and icon, loaded once for the composer's chips and the sent messages'.
/// A link that may be one-time or private is never loaded (`linkPreviews`).
@MainActor @Observable
public final class LinkPreviews {
    public static let shared = LinkPreviews()
    public private(set) var titles: [String: String] = [:]
    private(set) var icons: [String: PlatformImage] = [:]
    @ObservationIgnored private var asked: Set<String> = []

    /// What a chip for `url` reads: the page's title, else its host.
    public func label(_ url: String) -> String {
        linkLabel(name: titles[url] ?? linkHost(url: url))
    }

    /// `text` with each link as what its chip reads, for a title no chip can be drawn in.
    public func named(_ text: String) -> String {
        linksIn(text: text).reduce(text) { out, url in
            out.range(of: url).map { out.replacingCharacters(in: $0, with: label(url)) } ?? out
        }
    }

    /// What `url`'s chip draws from: a change means it is drawn again.
    func drawn(_ url: String) -> String {
        "\(url)|\(label(url))|\(icons[url] != nil)"
    }

    public func load(_ url: String) {
        guard !asked.contains(url), linkPreviews(url: url), let address = URL(string: url) else { return }
        asked.insert(url)
        let host = linkHost(url: url)
        UILog.info("link: loading \(host)")
        Task {
            let provider = LPMetadataProvider()
            guard let meta = try? await provider.startFetchingMetadata(for: address) else {
                UILog.info("link: \(host) did not load")
                return
            }
            titles[url] = meta.title
            UILog.info("link: \(host) title \(meta.title != nil) icon \(meta.iconProvider != nil)")
            _ = meta.iconProvider?.loadDataRepresentation(for: .image) { data, _ in
                guard let data else { return }
                Task { @MainActor in self.icons[url] = PlatformImage(data: data) }
            }
        }
    }
}

#if os(iOS)
extension NSAttributedString.Key {
    static let chipLink = NSAttributedString.Key("wheel.link")
}

/// A link's chip drawn as the one glyph that stands for it in the composer's text.
@MainActor
func linkChipAttachment(_ url: String, font: UIFont) -> NSAttributedString {
    let previews = LinkPreviews.shared
    let label = previews.label(url) as NSString
    let attributes: [NSAttributedString.Key: Any] = [.font: font, .foregroundColor: UIColor.label]
    let textSize = label.size(withAttributes: attributes)
    let side = (font.pointSize).rounded()
    let size = CGSize(width: ceil(textSize.width) + side + 14, height: ceil(font.lineHeight))
    let icon = previews.icons[url] ?? UIImage(systemName: "globe")?.withTintColor(.secondaryLabel, renderingMode: .alwaysOriginal)
    let image = UIGraphicsImageRenderer(size: size).image { _ in
        UIColor.tintColor.withAlphaComponent(0.2).setFill()
        UIBezierPath(roundedRect: CGRect(origin: .zero, size: size), cornerRadius: 5).fill()
        icon?.draw(in: CGRect(x: 4, y: (size.height - side) / 2, width: side, height: side))
        label.draw(at: CGPoint(x: side + 9, y: (size.height - textSize.height) / 2), withAttributes: attributes)
    }
    let attachment = NSTextAttachment(image: image)
    attachment.bounds = CGRect(x: 0, y: font.descender, width: size.width, height: size.height)
    attachment.accessibilityLabel = previews.label(url)
    let out = NSMutableAttributedString(attachment: attachment)
    out.addAttributes([.chipLink: url, .font: font, .foregroundColor: UIColor.label], range: NSRange(location: 0, length: out.length))
    return out
}

/// The composer's text on the iPhone: `text` is the message as it is sent, and each link in it
/// that was pasted (or put back) draws as its chip.
struct LinkTextView: UIViewRepresentable {
    @Binding var text: String
    @Binding var focused: Bool
    /// The least and most the text's box is tall.
    var heights: ClosedRange<CGFloat>
    /// True when the composer took the key.
    var key: (ComposerKey) -> Bool
    /// Takes the pictures a paste brings; nil leaves a paste to the text.
    var attach: (([ComposerDrop]) -> Void)?

    func makeCoordinator() -> Coordinator { Coordinator(self) }

    func makeUIView(context: Context) -> KeyTextView {
        let view = KeyTextView()
        view.delegate = context.coordinator
        view.backgroundColor = .clear
        view.showsVerticalScrollIndicator = false
        view.font = .preferredFont(forTextStyle: .body)
        view.textColor = .label
        view.typingAttributes = context.coordinator.plain
        view.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        view.accessibilityIdentifier = "composer text"
        context.coordinator.view = view
        context.coordinator.show(text, chipping: true)
        return view
    }

    func updateUIView(_ view: KeyTextView, context: Context) {
        context.coordinator.parent = self
        view.take = key
        view.attach = attach
        // Read what a chip draws from, so an arriving title or icon runs this again.
        let state = context.coordinator.chips().map(LinkPreviews.shared.drawn).joined()
        if context.coordinator.plainText() != text {
            context.coordinator.show(text, chipping: true)
        } else if state != context.coordinator.drawn {
            context.coordinator.refresh(state)
        }
        // Act on a change asked for, never on the value: an update during a resign still reads true and would take the keyboard back.
        let coordinator = context.coordinator
        if focused != coordinator.focused {
            coordinator.focused = focused
            let wanted = focused
            Task { @MainActor in
                if !wanted {
                    view.resignFirstResponder()
                } else if !view.becomeFirstResponder() {
                    coordinator.focused = false
                    coordinator.parent.focused = false
                }
            }
        }
    }

    func sizeThatFits(_ proposal: ProposedViewSize, uiView: KeyTextView, context: Context) -> CGSize? {
        guard let width = proposal.width, width < .infinity else { return nil }
        let height = uiView.sizeThatFits(CGSize(width: width, height: .greatestFiniteMagnitude)).height
        return CGSize(width: width, height: min(max(height, heights.lowerBound), heights.upperBound))
    }

    @MainActor final class Coordinator: NSObject, UITextViewDelegate {
        var parent: LinkTextView
        weak var view: KeyTextView?
        var drawn = ""
        /// Where the view last knew focus to be, from the binding or from UIKit.
        var focused = false
        /// The links that draw as chips; a link typed by hand is not one.
        private var chipped: Set<String> = []

        init(_ parent: LinkTextView) { self.parent = parent }

        var plain: [NSAttributedString.Key: Any] {
            [.font: UIFont.preferredFont(forTextStyle: .body), .foregroundColor: UIColor.label]
        }

        func chips() -> [String] {
            linksIn(text: parent.text).filter(chipped.contains)
        }

        /// The text as it is sent: each chip as its link.
        func plainText() -> String {
            guard let storage = view?.textStorage else { return "" }
            var out = ""
            let string = storage.string as NSString
            storage.enumerateAttribute(.chipLink, in: NSRange(location: 0, length: storage.length)) { link, range, _ in
                if let link = link as? String {
                    for at in range.location ..< NSMaxRange(range) {
                        out += linkBetween(before: out, url: link, after: string.substring(from: at + 1))
                    }
                } else {
                    out += string.substring(with: range)
                }
            }
            return out
        }

        /// A title or icon arrived: draw the chips again where they are, leaving the selection and
        /// undo alone. While text is being composed it waits for a later update.
        func refresh(_ state: String) {
            guard let view, view.markedTextRange == nil else { return }
            let storage = view.textStorage
            var chips: [(NSRange, String)] = []
            storage.enumerateAttribute(.chipLink, in: NSRange(location: 0, length: storage.length)) { link, range, _ in
                if let link = link as? String { chips.append((range, link)) }
            }
            let selected = view.selectedRange
            let font = UIFont.preferredFont(forTextStyle: .body)
            for (range, url) in chips {
                for at in range.location ..< NSMaxRange(range) {
                    storage.replaceCharacters(in: NSRange(location: at, length: 1), with: linkChipAttachment(url, font: font))
                }
            }
            view.selectedRange = selected
            drawn = state
            view.invalidateIntrinsicContentSize()
        }

        /// Draw `text`, the caret kept the same distance from the end. `chipping` takes every
        /// link in it as a chip: the client set the text, so none is half typed.
        func show(_ text: String, chipping: Bool) {
            guard let view else { return }
            if chipping { chipped.formUnion(linksIn(text: text)) }
            let after = view.textStorage.length - (view.selectedRange.location + view.selectedRange.length)
            let font = UIFont.preferredFont(forTextStyle: .body)
            let out = NSMutableAttributedString()
            var rest = Substring(text)
            var state = ""
            for url in linksIn(text: text) where chipped.contains(url) {
                var from = rest.startIndex
                // The same link inside backticks is code; its chip is a later one.
                while let code = rest.range(of: url, range: from ..< rest.endIndex), !text[..<code.lowerBound].filter({ $0 == "`" }).count.isMultiple(of: 2) {
                    from = code.upperBound
                }
                guard let at = rest.range(of: url, range: from ..< rest.endIndex) else { continue }
                out.append(NSAttributedString(string: String(rest[..<at.lowerBound]), attributes: plain))
                out.append(linkChipAttachment(url, font: font))
                state += LinkPreviews.shared.drawn(url)
                rest = rest[at.upperBound...]
                LinkPreviews.shared.load(url)
            }
            out.append(NSAttributedString(string: String(rest), attributes: plain))
            drawn = state
            view.attributedText = out
            view.typingAttributes = plain
            view.selectedRange = NSRange(location: max(out.length - after, 0), length: 0)
            view.invalidateIntrinsicContentSize()
        }

        func textView(_ textView: UITextView, shouldChangeTextIn range: NSRange, replacementText new: String) -> Bool {
            // A paste brings a whole link at once.
            if new.count >= 11 { chipped.formUnion(linksIn(text: new)) }
            return true
        }

        func textViewDidChange(_ textView: UITextView) {
            textView.typingAttributes = plain
            let now = plainText()
            parent.text = now
            let pending = linksIn(text: now).filter(chipped.contains).count
            var shown = 0
            textView.textStorage.enumerateAttribute(.chipLink, in: NSRange(location: 0, length: textView.textStorage.length)) { link, range, _ in
                if link != nil { shown += range.length }
            }
            // After the event: UIKit moves the caret again once a paste has told its delegate.
            if pending != shown { Task { @MainActor in self.show(self.plainText(), chipping: false) } }
        }

        func textViewDidChangeSelection(_ textView: UITextView) {
            // Typing beside a chip must not take on its link.
            if textView.markedTextRange == nil { textView.typingAttributes = plain }
        }

        func textViewDidBeginEditing(_ textView: UITextView) {
            focused = true
            if !parent.focused { parent.focused = true }
        }

        func textViewDidEndEditing(_ textView: UITextView) {
            focused = false
            if parent.focused { parent.focused = false }
        }
    }
}

/// A text view that offers a hardware keyboard's keys to the composer first, and copies a chip as
/// its link.
final class KeyTextView: UITextView {
    var take: (ComposerKey) -> Bool = { _ in false }
    var attach: (([ComposerDrop]) -> Void)?

    /// The text view alone offers no Paste for a pasteboard holding only a picture.
    override func canPerformAction(_ action: Selector, withSender sender: Any?) -> Bool {
        if action == #selector(paste(_:)), attach != nil, UIPasteboard.general.hasImages { return true }
        return super.canPerformAction(action, withSender: sender)
    }

    override func paste(_ sender: Any?) {
        UILog.info("composer: paste, images \(UIPasteboard.general.hasImages), types \(UIPasteboard.general.types.joined(separator: ","))")
        guard let attach, UIPasteboard.general.hasImages else { return super.paste(sender) }
        let items = UIPasteboard.general.itemProviders
        let pictures = items.filter { $0.hasItemConformingToTypeIdentifier(UTType.image.identifier) }
        // Before any text loads, so each picture has its chip, and holds Send, from this moment.
        attach(pictures.map { .pasted($0) })
        // The words copied along with a picture, on its own item or another.
        let worded = items.filter { $0.hasItemConformingToTypeIdentifier(UTType.plainText.identifier) }
        UILog.info("composer: pasted \(pictures.count) pictures, \(worded.count) texts")
        guard !worded.isEmpty else { return }
        Task { @MainActor in
            var words: [String] = []
            for item in worded {
                let text: String? = await withCheckedContinuation { done in
                    _ = item.loadObject(ofClass: String.self) { text, _ in done.resume(returning: text) }
                }
                if let text { words.append(text) }
            }
            insertText(words.joined(separator: "\n"))
        }
    }

    override var keyCommands: [UIKeyCommand]? {
        // While an input method composes, these keys are its own.
        guard markedTextRange == nil else { return nil }
        let keys: [(String, UIKeyModifierFlags, ComposerKey)] = [
            (UIKeyCommand.inputUpArrow, [], .up), (UIKeyCommand.inputDownArrow, [], .down), ("\t", [], .tab),
            (UIKeyCommand.inputEscape, [], .escape), ("\r", [], .enter), ("\r", .shift, .shiftEnter), ("\r", .control, .controlEnter),
            ("\r", .command, .commandEnter), ("\r", .alternate, .commandEnter),
        ]
        return keys.map { input, flags, _ in
            let command = UIKeyCommand(input: input, modifierFlags: flags, action: #selector(pressed(_:)))
            command.wantsPriorityOverSystemBehavior = true
            return command
        }
    }

    @objc private func pressed(_ command: UIKeyCommand) {
        let key: ComposerKey? = switch (command.input, command.modifierFlags) {
        case (UIKeyCommand.inputUpArrow, _): .up
        case (UIKeyCommand.inputDownArrow, _): .down
        case (UIKeyCommand.inputEscape, _): .escape
        case ("\t", _): .tab
        case ("\r", .shift): .shiftEnter
        case ("\r", .control): .controlEnter
        case ("\r", .command), ("\r", .alternate): .commandEnter
        case ("\r", _): .enter
        default: nil
        }
        guard let key, !take(key) else { return }
        // Not the composer's: what the key does in any text view.
        switch key {
        case .shiftEnter, .enter: insertText("\n")
        case .up, .down:
            guard let at = selectedTextRange?.start,
                  let to = position(from: at, in: key == .up ? .up : .down, offset: 1) else { return }
            selectedTextRange = textRange(from: to, to: to)
        default: break
        }
    }

    override func copy(_ sender: Any?) {
        guard selectedRange.length > 0 else { return }
        var out = ""
        textStorage.enumerateAttribute(.chipLink, in: selectedRange) { link, range, _ in
            out += (link as? String).map { String(repeating: $0, count: range.length) } ?? (textStorage.string as NSString).substring(with: range)
        }
        UIPasteboard.general.string = out
    }

    override func cut(_ sender: Any?) {
        copy(sender)
        replace(selectedTextRange ?? UITextRange(), withText: "")
    }
}
#endif

extension PlatformImage {
    /// The image drawn `side` points square, for a line of text.
    func fitted(_ side: CGFloat) -> PlatformImage {
        #if os(iOS)
        UIGraphicsImageRenderer(size: CGSize(width: side, height: side)).image { _ in draw(in: CGRect(x: 0, y: 0, width: side, height: side)) }
        #else
        let copy = self.copy() as? NSImage ?? self
        copy.size = NSSize(width: side, height: side)
        return copy
        #endif
    }
}
