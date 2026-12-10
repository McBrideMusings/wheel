import CoreGraphics
import Foundation
import Testing
@testable import WheelUI

struct StreamGeometryTests {
    @Test func theRelayTargetNamesThePaneAndTheStreamAndEscapesThem() {
        #expect(StreamGeometry.relayTarget(pane: "p859", stream: "moonlight.dev") == "/stream?pane=p859&stream=moonlight.dev")
        #expect(StreamGeometry.relayTarget(pane: "a b", stream: "x&y") == "/stream?pane=a%20b&stream=x%26y")
    }

    @Test func aTouchFallsInTheVideoInItsPixelsFromTheTopLeft() {
        let video = CGSize(width: 1920, height: 1080)
        let bounds = CGRect(x: 0, y: 0, width: 400, height: 400)
        // Fitted, the 16:9 picture sits in the middle band, y 87.5 to 312.5; the band's top left is the video's.
        #expect(StreamGeometry.videoPoint(CGPoint(x: 0, y: 87.5), in: bounds, size: video, fills: false) == CGPoint(x: 0, y: 0))
        #expect(StreamGeometry.videoPoint(CGPoint(x: 200, y: 200), in: bounds, size: video, fills: false) == CGPoint(x: 960, y: 540))
        // A touch in the black bar clamps to the picture's edge, and nothing is sent before the size is known.
        #expect(StreamGeometry.videoPoint(CGPoint(x: 400, y: 0), in: bounds, size: video, fills: false) == CGPoint(x: 1920, y: 0))
        #expect(StreamGeometry.videoPoint(CGPoint(x: 1, y: 1), in: bounds, size: nil, fills: false) == nil)
    }
}
