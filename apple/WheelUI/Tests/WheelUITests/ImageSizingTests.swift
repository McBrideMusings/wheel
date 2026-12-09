#if os(macOS)
import AppKit
import Foundation
import SwiftUI
import Testing
@testable import WheelUI

/// An Image's `resizable` and the `scaledToFit`, `scaledToFill` and `aspectRatio` modifiers, as the page's mapper applies
/// them, laid out by SwiftUI in a 240x160 box: where the picture's pixels land.
@MainActor
struct ImageSizingTests {
    /// The drawn box of a solid red 486x1018 picture, in points, inside a 240x160 box, for the Image's `modifiers`.
    private func drawn(_ modifiers: String) throws -> CGRect {
        let pane = PluginPane()
        pane.load(source: "return { view = function() return ui.Image{ url = \"file:///tall.png\", modifiers = \(modifiers) } end }", chunk: "image.luau")
        #expect(pane.error == nil)
        let node = try #require(pane.tree.root)
        let picture = NSImage(size: NSSize(width: 486, height: 1018), flipped: false) { rect in
            NSColor.red.setFill()
            rect.fill()
            return true
        }
        // What PaneImage draws for a resizable Image, inside the page's own modifiers.
        let view = Image(nsImage: picture).resizable().paneModified(node, tree: pane.tree).frame(width: 240, height: 160).clipped()
        let renderer = ImageRenderer(content: view)
        renderer.scale = 1
        let cg = try #require(renderer.cgImage)
        let rep = NSBitmapImageRep(cgImage: cg)
        var (minX, minY, maxX, maxY) = (Int.max, Int.max, -1, -1)
        for y in 0..<rep.pixelsHigh {
            for x in 0..<rep.pixelsWide {
                guard let c = rep.colorAt(x: x, y: y), c.alphaComponent > 0.5, c.redComponent > 0.5 else { continue }
                (minX, minY, maxX, maxY) = (min(minX, x), min(minY, y), max(maxX, x), max(maxY, y))
            }
        }
        return maxX < 0 ? .zero : CGRect(x: minX, y: minY, width: maxX - minX + 1, height: maxY - minY + 1)
    }

    @Test func scaledToFitDrawsTheWholePictureInsideTheOffer() throws {
        let r = try drawn(#"{ { resizable = true }, { scaledToFit = true }, { frame = { maxWidth = "infinity", maxHeight = "infinity", alignment = "center" } } }"#)
        // 160 tall and 160 * 486 / 1018 = 76.4 wide, centred: 82 to 158.
        #expect(r.height == 160)
        #expect(abs(r.width - 76.4) <= 1.5)
        #expect(abs(r.midX - 120) <= 1.5)
    }

    @Test func scaledToFillCoversTheOffer() throws {
        let r = try drawn(#"{ { resizable = true }, { scaledToFill = true }, { frame = { maxWidth = "infinity", maxHeight = "infinity", alignment = "center" } } }"#)
        #expect(r == CGRect(x: 0, y: 0, width: 240, height: 160))
    }

    @Test func aspectRatioShapesTheOffer() throws {
        let r = try drawn(#"{ { resizable = true }, { aspectRatio = { ratio = 2, contentMode = "fit" } }, { frame = { maxWidth = "infinity", maxHeight = "infinity", alignment = "center" } } }"#)
        // The largest 2:1 inside 240x160: 240x120.
        #expect(abs(r.width - 240) <= 1 && abs(r.height - 120) <= 1)
    }
}
#endif
