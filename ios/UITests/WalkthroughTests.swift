import XCTest

/// Walks the app against a real daemon. Point it at one with
/// `TEST_RUNNER_ARIATUI_URL=http://host:port xcodebuild test …`; it adds and
/// cancels downloads there, so don't use one that matters. Screenshots go to
/// `TEST_RUNNER_SHOTS` when set.
final class WalkthroughTests: XCTestCase {
    private let app = XCUIApplication()
    private var address = ""

    override func setUpWithError() throws {
        let environment = ProcessInfo.processInfo.environment
        address = try XCTUnwrap(environment["ARIATUI_URL"].flatMap { $0.isEmpty ? nil : $0 } ?? { throw XCTSkip("no daemon to test against") }())
        continueAfterFailure = false
    }

    private func shot(_ name: String) {
        guard let folder = ProcessInfo.processInfo.environment["SHOTS"] else { return }
        try? XCUIScreen.main.screenshot().pngRepresentation.write(to: URL(fileURLWithPath: "\(folder)/\(name).png"))
    }

    private func wait(_ element: XCUIElement, _ seconds: Double = 8, line: UInt = #line) {
        XCTAssert(element.waitForExistence(timeout: seconds), "missing \(element)", line: line)
    }

    /// Opens the app with the daemon paired, pairing it first if needed.
    private func openPaired() {
        app.launch()
        if app.buttons["Enter an address instead"].waitForExistence(timeout: 2) {
            app.buttons["Enter an address instead"].tap()
            let field = app.textFields.firstMatch
            wait(field)
            field.tap()
            field.typeText(address)
            app.buttons["Next"].firstMatch.tap()
            wait(app.staticTexts["Connected · Tailnet"])
            // It introduces itself, so nobody has to read an address.
            wait(app.textFields.matching(NSPredicate(format: "value != 'New device'")).firstMatch)
            shot("pair")
            expectNoAddresses()
            app.buttons["Add device"].tap()
        }
        wait(app.staticTexts["ubuntu-26.04-desktop-amd64.iso"].firstMatch)
    }

    func testScreens() {
        openPaired()
        sleep(3)
        shot("downloads")
        expectNoAddresses()
        app.staticTexts["ubuntu-26.04-desktop-amd64.iso"].firstMatch.tap()
        wait(app.navigationBars["Download"])
        sleep(3)
        shot("detail")
        app.navigationBars.buttons.firstMatch.tap()

        app.tabBars.buttons["History"].tap()
        sleep(1)
        shot("history")
        app.tabBars.buttons["Speed"].tap()
        sleep(1)
        shot("speed")
        app.swipeUp()
        sleep(1)
        shot("speed-2")
        app.tabBars.buttons["Settings"].tap()
        sleep(1)
        shot("settings")
        for page in ["Devices", "Folders", "Built-in torrents", "qBittorrent", "Discord alerts", "Access", "Status"] {
            app.staticTexts[page].firstMatch.tap()
            wait(app.navigationBars[page])
            sleep(1)
            // Access lists the networks that are let in, which are addresses.
            if page != "Access" { expectNoAddresses() }
            shot("settings-" + page.lowercased().replacingOccurrences(of: " ", with: "-"))
            app.navigationBars.buttons.firstMatch.tap()
        }
    }

    /// Needs a qBittorrent with "Sintel (2010) 4K" downloading and "Tears of
    /// Steel (2012)" stopped.
    func testTorrents() {
        openPaired()
        app.tabBars.buttons["Torrents"].tap()
        let row = app.staticTexts["Sintel (2010) 4K"].firstMatch
        wait(row)
        sleep(4)
        shot("torrents")
        expectNoAddresses()
        row.tap()
        wait(app.navigationBars["Torrent"])
        sleep(4)
        shot("torrent")
        app.segmentedControls.buttons["Files"].tap()
        let skip = app.descendants(matching: .any).matching(NSPredicate(format: "label CONTAINS 'German.srt'")).firstMatch
        wait(skip)
        shot("torrent-files")
        app.segmentedControls.buttons["Trackers"].tap()
        sleep(1)
        shot("torrent-trackers")
        app.segmentedControls.buttons["Peers"].tap()
        sleep(1)
        shot("torrent-peers")
        app.segmentedControls.buttons["Info"].tap()
        app.staticTexts["Limits"].firstMatch.tap()
        wait(app.navigationBars["Limits"])
        app.segmentedControls.buttons["When…"].tap()
        shot("torrent-limits")
        app.buttons["Cancel"].firstMatch.tap()
        app.navigationBars.buttons.firstMatch.tap()

        let stopped = app.staticTexts["Tears of Steel (2012)"].firstMatch
        wait(stopped)
        stopped.press(forDuration: 1.2)
        sleep(1)
        shot("torrent-menu")
        app.buttons["Category and tags…"].firstMatch.tap()
        wait(app.navigationBars["Labels"])
        shot("torrent-labels")
        app.buttons["Cancel"].firstMatch.tap()

        sleep(1)
        // By position: right after a sheet closes, iOS 15 still reports where
        // the button was behind it.
        app.coordinate(withNormalizedOffset: CGVector(dx: 0.805, dy: 0.082)).tap()
        wait(app.buttons["qBittorrent settings"].firstMatch, 4)
        shot("torrent-options")
        app.buttons["qBittorrent settings"].firstMatch.tap()
        wait(app.navigationBars["qBittorrent"])
        sleep(2)
        shot("qbt-settings")
        app.swipeUp()
        app.staticTexts["Queue"].firstMatch.tap()
        wait(app.navigationBars["Queue"])
        sleep(1)
        shot("qbt-queue")
    }

    /// Menus have to survive the screen behind them refreshing.
    func testMenusStayOpen() {
        openPaired()
        for (tab, menu, item) in [("Downloads", "Queue options", "Pause all"), ("Torrents", "Torrent options", "qBittorrent settings")] {
            app.tabBars.buttons[tab].tap()
            sleep(2)
            app.buttons[menu].firstMatch.tap()
            wait(app.buttons[item].firstMatch, 3)
            sleep(5)
            shot("menu-" + tab.lowercased())
            XCTAssert(app.buttons[item].firstMatch.exists, "the menu on \(tab) closed by itself")
            app.coordinate(withNormalizedOffset: CGVector(dx: 0.3, dy: 0.9)).tap()
            sleep(1)
        }
    }

    /// Adds a torrent by link, leaving out a file, then removes it. Needs
    /// `TEST_RUNNER_TORRENT_URL`, a link to a torrent with several files.
    func testAddingATorrent() throws {
        guard let link = ProcessInfo.processInfo.environment["TORRENT_URL"] else { throw XCTSkip("no torrent to add") }
        openPaired()
        app.tabBars.buttons["Torrents"].tap()
        app.buttons["Add torrent"].firstMatch.tap()
        let field = app.textFields["Link or magnet"]
        wait(field)
        field.tap()
        field.typeText(link)
        let files = app.staticTexts["Files"].firstMatch
        wait(files, 12)
        sleep(1)
        shot("add-torrent")
        field.typeText("\n")
        sleep(1)
        files.tap()
        wait(app.navigationBars["Files"])
        let skip = app.buttons.matching(NSPredicate(format: "label BEGINSWITH 'Skip 02'")).firstMatch
        wait(skip)
        skip.tap()
        sleep(1)
        shot("add-torrent-files")
        app.navigationBars.buttons.firstMatch.tap()
        wait(app.descendants(matching: .any).matching(NSPredicate(format: "label CONTAINS '7 of 8'")).firstMatch)
        app.buttons["Download"].firstMatch.tap()
        let row = app.staticTexts["LibriVox - Sherlock Holmes"].firstMatch
        wait(row, 12)
        sleep(2)
        shot("torrent-added")
        row.swipeLeft()
        app.buttons["Remove"].firstMatch.tap()
        wait(app.buttons["Remove and delete files"])
        shot("torrent-remove")
        app.buttons["Remove and delete files"].tap()
        let gone = expectation(for: NSPredicate(format: "exists == false"), evaluatedWith: row)
        wait(for: [gone], timeout: 10)
    }

    /// Needs a second machine on the same tailnet as the first.
    func testSyncingTheSchedule() throws {
        openPaired()
        app.tabBars.buttons["Speed"].tap()
        app.swipeUp()
        if app.buttons["Stop syncing"].exists { app.buttons["Stop syncing"].tap() }
        let sync = app.buttons["Sync with another device…"].firstMatch
        wait(sync)
        sync.tap()
        guard let other = ProcessInfo.processInfo.environment["OTHER_MACHINE"] else { throw XCTSkip("no second machine") }
        wait(app.staticTexts[other].firstMatch, 12)
        shot("sync-pick")
        expectNoAddresses()
        app.staticTexts[other].firstMatch.tap()
        wait(app.buttons["Keep in sync"])
        shot("sync-confirm")
        app.buttons["Keep in sync"].tap()
        wait(app.buttons["Stop syncing"], 15)
        sleep(3)
        shot("synced")
        app.buttons["Stop syncing"].tap()
        let stopped = expectation(for: NSPredicate(format: "exists == false"), evaluatedWith: app.buttons["Stop syncing"])
        wait(for: [stopped], timeout: 8)
    }

    private func expectNoAddresses(line: UInt = #line) {
        let address = NSPredicate(format: "label MATCHES %@", #".*\d{1,3}\.\d{1,3}\.\d{1,3}\.\d{1,3}.*"#)
        let shown = app.staticTexts.matching(address).allElementsBoundByIndex.map(\.label)
            // Links and paths belong to the downloads themselves.
            .filter { !$0.contains("/") }
        XCTAssertEqual(shown, [], line: line)
    }

    func testAddingAndCancelling() {
        openPaired()
        app.buttons["Add download"].firstMatch.tap()
        let field = app.textFields["Link or magnet"]
        wait(field)
        field.tap()
        field.typeText("http://127.0.0.1:18999/annual-report.pdf")
        wait(app.textFields["File name"])
        sleep(1)
        // Editing the name and batch changes the footers around them.
        app.textFields["File name"].tap()
        app.textFields["File name"].typeText("x")
        app.swipeUp()
        app.textFields["None"].tap()
        app.textFields["None"].typeText("12")
        sleep(1)
        shot("add")
        app.staticTexts["More options"].tap()
        app.switches["Add paused"].firstMatch.tap()
        shot("add-options")
        app.buttons["Download"].firstMatch.tap()
        let row = app.staticTexts.matching(NSPredicate(format: "label BEGINSWITH 'annual-report'")).firstMatch
        wait(row, 12)
        shot("added")
        row.swipeLeft()
        app.buttons["Cancel"].firstMatch.tap()
        wait(app.buttons["Cancel and delete files"])
        shot("cancel")
        app.buttons["Cancel and delete files"].tap()
        let gone = expectation(for: NSPredicate(format: "exists == false"), evaluatedWith: row)
        wait(for: [gone], timeout: 10)
    }

    func testSharing() {
        openPaired()
        setSharesWithoutAsking(false)
        let safari = shareFromSafari()
        wait(safari.buttons["Download"].firstMatch)
        sleep(2)
        shot("share")
        safari.buttons["Download"].firstMatch.tap()
        expectShared()
    }

    func testSharingWithoutAsking() {
        openPaired()
        setSharesWithoutAsking(true)
        _ = shareFromSafari()
        expectShared()
    }

    private func setSharesWithoutAsking(_ on: Bool) {
        app.tabBars.buttons["Settings"].tap()
        let toggle = app.switches["Share without asking"].firstMatch
        wait(toggle)
        if toggle.value as? String != (on ? "1" : "0") { toggle.tap() }
        XCTAssertEqual(toggle.value as? String, on ? "1" : "0")
        app.tabBars.buttons["Downloads"].tap()
    }

    private func shareFromSafari() -> XCUIApplication {
        let safari = XCUIApplication(bundleIdentifier: "com.apple.mobilesafari")
        safari.launch()
        // The address bar is a button until it's tapped.
        let bar = safari.descendants(matching: .any).matching(NSPredicate(format: "label == 'Address'")).firstMatch
        wait(bar)
        bar.tap()
        sleep(1)
        safari.typeText("http://127.0.0.1:18999/notes.txt\n")
        sleep(3)
        safari.buttons["ShareButton"].firstMatch.tap()
        sleep(2)
        // The row of apps isn't exposed to tests, so this goes by position: the
        // app was installed last, which puts it just before "More".
        func point(_ x: Double) -> XCUICoordinate { safari.coordinate(withNormalizedOffset: CGVector(dx: x, dy: 0.62)) }
        for _ in 0..<3 {
            point(0.9).press(forDuration: 0.05, thenDragTo: point(0.1))
            sleep(1)
        }
        point(0.65).tap()
        return safari
    }

    private func expectShared() {
        sleep(3)
        app.activate()
        // Searching finds it wherever the queue put it.
        app.swipeDown()
        let search = app.searchFields.firstMatch
        wait(search)
        search.tap()
        search.typeText("notes")
        let row = app.staticTexts["notes.txt"].firstMatch
        let found = row.waitForExistence(timeout: 5)
        shot("shared")
        XCTAssert(found, "the shared link didn't arrive")
    }

    /// Forecasts and Starlink. Needs a daemon with downloads behind a dish.
    func testStarlinkAndForecasts() throws {
        app.launch()
        if app.buttons["Enter an address instead"].waitForExistence(timeout: 2) {
            app.buttons["Enter an address instead"].tap()
            let field = app.textFields.firstMatch
            wait(field)
            field.tap()
            field.typeText(address)
            app.buttons["Next"].firstMatch.tap()
            wait(app.buttons["Add device"])
            sleep(2)
            app.buttons["Add device"].tap()
        }
        let row = app.staticTexts["Starlink"].firstMatch
        guard row.waitForExistence(timeout: 10) else { throw XCTSkip("no Starlink there") }
        sleep(3)
        shot("star-downloads")
        row.tap()
        wait(app.navigationBars["Starlink"])
        sleep(5)
        shot("star-1")
        for page in 2...5 {
            app.swipeUp()
            sleep(1)
            shot("star-\(page)")
        }
        app.navigationBars["Starlink"].buttons["Starlink settings"].tap()
        wait(app.navigationBars["Starlink settings"])
        shot("star-settings")
        app.buttons["Cancel"].tap()
        app.navigationBars["Starlink"].buttons.firstMatch.tap()
        wait(app.buttons["Add download"])
        sleep(1)

        app.cells.containing(NSPredicate(format: "label CONTAINS '.iso' OR label CONTAINS '.zip'")).firstMatch.tap()
        wait(app.navigationBars["Download"])
        wait(app.staticTexts["Done around"])
        sleep(6)
        shot("forecast")
        app.swipeUp()
        sleep(1)
        shot("forecast-2")
    }
}
