import XCTest

@testable import WheelKit

final class HomeSwipeTests: XCTestCase {
    func testAThirdOfTheWidthOrARightwardFlickGoesHome() {
        XCTAssertTrue(HomeSwipe.goesHome(translation: 140, velocity: 0, width: 390))
        XCTAssertFalse(HomeSwipe.goesHome(translation: 120, velocity: 0, width: 390))
        XCTAssertTrue(HomeSwipe.goesHome(translation: 40, velocity: 900, width: 390))
        XCTAssertFalse(HomeSwipe.goesHome(translation: 300, velocity: -900, width: 390), "flicked back")
        XCTAssertFalse(HomeSwipe.goesHome(translation: 0, velocity: 900, width: 390), "never moved")
    }
}
