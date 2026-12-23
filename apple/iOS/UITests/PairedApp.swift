import XCTest

extension XCUIApplication {
    /// The app paired with `pair` (a `WHEEL_PAIR_JSON` code). It forwards `WHEEL_FORGET_SERVERS`
    /// from the runner, because a pool simulator's Keychain outlives an uninstall and holds earlier pairings.
    static func paired(_ pair: String) -> XCUIApplication {
        let app = XCUIApplication()
        app.launchEnvironment["WHEEL_PAIR_JSON"] = pair
        app.launchEnvironment["WHEEL_FORGET_SERVERS"] = ProcessInfo.processInfo.environment["WHEEL_FORGET_SERVERS"]
        return app
    }

    /// Opens a space from home with a real tap, once paired: the one named, else the first row.
    func openSpace(_ name: String? = nil, timeout: TimeInterval = 40, file: StaticString = #filePath, line: UInt = #line) {
        let row = name.map { buttons["space \($0)"] }
            ?? buttons.matching(NSPredicate(format: "identifier BEGINSWITH 'space '")).firstMatch
        XCTAssertTrue(row.waitForExistence(timeout: timeout), "home lists \(name ?? "a space") once paired", file: file, line: line)
        row.tap()
    }

    /// The shown page's header back.
    var pageBack: XCUIElement {
        buttons.matching(NSPredicate(format: "identifier == 'page back'")).firstMatch
    }

    /// The shown page's title: the name and its second line.
    var pageTitle: XCUIElement {
        descendants(matching: .any).matching(NSPredicate(format: "identifier == 'page title'")).firstMatch
    }

    /// What opens the panes list from the shown page: its panes stack. The pager keeps
    /// its neighbours' headers in the tree, so the one on screen is the hittable one.
    var panesOpener: XCUIElement {
        let all = buttons.matching(NSPredicate(format: "identifier == 'panes button'"))
        return all.allElementsBoundByIndex.first { $0.isHittable } ?? all.firstMatch
    }

    /// The shown page's name, which opens its pane's menu: the pager keeps its neighbours' headers in the tree, so the one on screen is the hittable one.
    var paneMenu: XCUIElement {
        let all = buttons.matching(NSPredicate(format: "identifier == 'page title'"))
        return all.allElementsBoundByIndex.first { $0.isHittable } ?? all.firstMatch
    }

    /// The shown page's ⋯, which acts on the space.
    var spaceMenu: XCUIElement {
        let all = buttons.matching(NSPredicate(format: "label == 'Space menu'"))
        return all.allElementsBoundByIndex.first { $0.isHittable } ?? all.firstMatch
    }

    /// Relaunches on the pairing the Keychain kept: no code, and nothing forgotten.
    func relaunchFromKeychain() {
        terminate()
        launchEnvironment["WHEEL_PAIR_JSON"] = nil
        launchEnvironment["WHEEL_FORGET_SERVERS"] = nil
        launch()
    }
}
