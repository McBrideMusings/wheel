import SwiftUI
import WheelKit
#if canImport(UIKit)
import UIKit
#endif

/// What a long press on a reply's file or web link offers: the Mac's link menu
/// (`clients/gpui/core/src/link_menu.rs`) without the items only a Mac has.
public enum LinkMenuItem: String, Sendable {
    case attach
    case copyLink = "copy-link"
    case copyAbsolute = "copy-absolute"
    case copyRelative = "copy-relative"
    case copyFilename = "copy-filename"
    case openInBrowser = "open-default"

    public var title: String {
        switch self {
        case .attach: "Attach as context"
        case .copyLink: "Copy link"
        case .copyAbsolute: "Absolute path"
        case .copyRelative: "Relative path"
        case .copyFilename: "Filename"
        case .openInBrowser: "Open in Default Browser"
        }
    }

    public var symbol: String {
        switch self {
        case .attach: "paperclip"
        case .copyLink: "link"
        case .copyAbsolute, .copyRelative, .copyFilename: "doc.on.doc"
        case .openInBrowser: "safari"
        }
    }

    /// The text this item copies or attaches for `address`, a page's URL or a file's absolute
    /// path, with `folder` the chat pane's directory.
    public func text(_ address: String, folder: String) -> String {
        switch self {
        case .copyRelative:
            let root = folder.hasSuffix("/") ? String(folder.dropLast()) : folder
            guard !root.isEmpty, address.hasPrefix(root + "/"), address.count > root.count + 1 else { return address }
            return String(address.dropFirst(root.count + 1))
        case .copyFilename:
            return address.split(separator: "/").last.map(String.init) ?? address
        default:
            return address
        }
    }
}

#if os(iOS)
/// A transparent target over each line of each file and web link of one reply: a tap follows the
/// link as before, and a long press opens the link's menu in place of the message's.
struct LinkTargets: View {
    @Environment(\.chatLinks) private var links
    let prose: RenderedProse
    let drawn: DrawnText?
    let chat: AgentChat
    let row: Int

    private struct Target: Identifiable {
        let id: Int
        let rect: CGRect
        let url: URL
        let action: ChatLinkAction
    }

    private var targets: [Target] {
        guard let drawn else { return [] }
        var out: [Target] = []
        for link in prose.links {
            guard let url = URL(string: link.url), let action = ChatLinkAction(url: url) else { continue }
            switch action {
            case .web, .file: break
            default: continue
            }
            for rect in drawn.rects(for: link.range) {
                out.append(Target(id: out.count, rect: rect, url: url, action: action))
            }
        }
        return out
    }

    var body: some View {
        ZStack(alignment: .topLeading) {
            Color.clear.allowsHitTesting(false)
            ForEach(targets) { target in
                let (address, folder) = address(of: target.action)
                LinkTarget(
                    address: address,
                    open: { chat.selection.linkOpeners[row]?(target.url) },
                    menu: { menu(target.action, address: address, folder: folder) })
                    .frame(width: target.rect.width, height: target.rect.height)
                    .padding(.leading, max(0, target.rect.minX))
                    .padding(.top, max(0, target.rect.minY))
            }
        }
    }

    private func address(of action: ChatLinkAction) -> (address: String, folder: String) {
        switch action {
        case let .web(url): (url, "")
        case let .file(path, _): (links?.absolutePath(path, agent: chat.name) ?? path, links?.locate(chat.name)?.cwd ?? "")
        default: ("", "")
        }
    }

    private func menu(_ action: ChatLinkAction, address: String, folder: String) -> UIMenu {
        func item(_ item: LinkMenuItem) -> UIAction {
            UIAction(title: item.title, image: UIImage(systemName: item.symbol)) { _ in
                run(item, address, folder)
            }
        }
        guard case .web = action else {
            let copies = UIMenu(title: "Copy", image: UIImage(systemName: "doc.on.doc"),
                                children: [item(.copyAbsolute), item(.copyRelative), item(.copyFilename)])
            return UIMenu(children: [item(.attach), copies])
        }
        let first = UIMenu(options: .displayInline, children: [item(.attach), item(.copyLink)])
        let browser = item(.openInBrowser)
        if URL(string: address).flatMap({ external($0) }) == nil {
            browser.attributes = .disabled
            browser.subtitle = "Only Wheel can reach this machine"
        }
        return UIMenu(children: [first, browser])
    }

    private func external(_ url: URL) -> URL? {
        guard let links else { return url }
        return links.externalPage(url)
    }

    private func run(_ item: LinkMenuItem, _ address: String, _ folder: String) {
        UILog.info("reply \(row) of \(chat.name): link menu \(item.rawValue) \(address)")
        switch item {
        case .attach: chat.attachAsContext(address)
        case .openInBrowser:
            if let url = URL(string: address), let target = external(url) { UIApplication.shared.open(target) }
        default: copyToPasteboard(item.text(address, folder: folder))
        }
    }
}

/// One link's touch area as a UIKit view. The transcript is a `List`, which gives a row one
/// SwiftUI `contextMenu`; a `UIContextMenuInteraction` on a view inside the row takes the press
/// over that view ahead of it.
private struct LinkTarget: UIViewRepresentable {
    let address: String
    let open: () -> Void
    let menu: () -> UIMenu

    func makeCoordinator() -> Coordinator { Coordinator(self) }

    func makeUIView(context: Context) -> UIView {
        let view = UIView()
        view.addGestureRecognizer(UITapGestureRecognizer(target: context.coordinator, action: #selector(Coordinator.tap)))
        view.addInteraction(UIContextMenuInteraction(delegate: context.coordinator))
        view.isAccessibilityElement = true
        view.accessibilityTraits = .link
        view.accessibilityIdentifier = "reply link"
        view.accessibilityLabel = address
        return view
    }

    func updateUIView(_ view: UIView, context: Context) {
        context.coordinator.target = self
        view.accessibilityLabel = address
    }

    final class Coordinator: NSObject, UIContextMenuInteractionDelegate {
        var target: LinkTarget
        init(_ target: LinkTarget) { self.target = target }

        @objc func tap() { target.open() }

        func contextMenuInteraction(_ interaction: UIContextMenuInteraction,
                                    configurationForMenuAtLocation location: CGPoint) -> UIContextMenuConfiguration? {
            let address = target.address
            let menu = target.menu()
            return UIContextMenuConfiguration(identifier: nil, previewProvider: { Self.preview(address) }) { _ in menu }
        }

        /// The address in full, lifted above the menu.
        private static func preview(_ address: String) -> UIViewController {
            let host = UIHostingController(rootView: Text(address).font(.callout).lineLimit(4).padding(14))
            host.preferredContentSize = host.sizeThatFits(in: CGSize(width: 320, height: 160))
            return host
        }
    }
}
#endif
