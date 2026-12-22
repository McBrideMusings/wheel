import Testing
@testable import WheelUI

struct LinkMenuTests {
    @Test func copiesPathsInsideAndOutsideTheFolder() {
        #expect(LinkMenuItem.copyRelative.text("/w/proj/src/a.rs", folder: "/w/proj/") == "src/a.rs")
        #expect(LinkMenuItem.copyRelative.text("/w/project2/a.rs", folder: "/w/proj") == "/w/project2/a.rs")
        #expect(LinkMenuItem.copyFilename.text("/w/proj/src/a.rs", folder: "/w/proj") == "a.rs")
        #expect(LinkMenuItem.copyAbsolute.text("/w/proj/src/a.rs", folder: "/w/proj") == "/w/proj/src/a.rs")
    }
}
