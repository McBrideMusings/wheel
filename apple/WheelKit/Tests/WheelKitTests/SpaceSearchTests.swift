import XCTest
@testable import WheelKit

final class SpaceSearchTests: XCTestCase {
    func testQueryFindsAnyFieldAndNeverTheHomeFolder() {
        let fields = ["alpha", "Main", "dev", SpaceSearch.folder("/home/sam/Freelance/poker")]
        for query in ["", "ALP", "main", "dev", "freelance", "poker"] {
            XCTAssertTrue(SpaceSearch.matches(query, fields), query)
        }
        for query in ["sam", "home", "chess"] {
            XCTAssertFalse(SpaceSearch.matches(query, fields), query)
        }
    }
}
