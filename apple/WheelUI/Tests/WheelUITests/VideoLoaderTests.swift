import AVFoundation
import Testing
@testable import WheelUI

@Suite struct VideoLoaderTests {
    @Test func wheeldsContentTypeNamesTheType() {
        #expect(VideoLoader.type(mime: "video/quicktime", path: "/a/clip") == AVFileType.mov.rawValue)
        #expect(VideoLoader.type(mime: "audio/mpeg", path: "/a/song") == AVFileType.mp3.rawValue)
    }

    @Test func theExtensionNamesTheTypeWhenWheeldSaysNothingUseful() {
        #expect(VideoLoader.type(mime: "application/octet-stream", path: "/a/tone.m4a") == AVFileType.m4a.rawValue)
        #expect(VideoLoader.type(mime: nil, path: "/a/clip.mp4") == AVFileType.mp4.rawValue)
    }

    @Test func anythingElseIsReadAsMPEG4() {
        #expect(VideoLoader.type(mime: nil, path: "/a/notes.txt") == AVFileType.mp4.rawValue)
    }
}
