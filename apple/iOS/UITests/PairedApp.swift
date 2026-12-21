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

    /// The shown page's header back: a chat's, or any other page's.
    var pageBack: XCUIElement {
        buttons.matching(NSPredicate(format: "identifier IN {'agent back', 'page back'}")).firstMatch
    }

    /// The shown page's title: a chat's pill, or the name and its second line on any other page.
    var pageTitle: XCUIElement {
        descendants(matching: .any).matching(NSPredicate(format: "identifier IN {'agent-header', 'page title'}")).firstMatch
    }

    /// What opens the panes list from the shown page: a chat's title pill, or any other page's panes stack. The pager keeps
    /// its neighbours' headers in the tree, so the one on screen is the hittable one.
    var panesOpener: XCUIElement {
        let all = buttons.matching(NSPredicate(format: "identifier IN {'agent-header', 'panes button'}"))
        return all.allElementsBoundByIndex.first { $0.isHittable } ?? all.firstMatch
    }

    /// The shown page's ⋯: the pager keeps its neighbours' headers in the tree, so the one on screen is the hittable one.
    var paneMenu: XCUIElement {
        let all = buttons.matching(NSPredicate(format: "label == 'Pane menu'"))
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
