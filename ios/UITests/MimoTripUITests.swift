import XCTest

final class MimoTripUITests: XCTestCase {
    // Only run on a clean, disposable simulator. No clipboard, Keychain writes or VPN changes.
    @MainActor
    func testRoutingAndTools() throws {
        #if targetEnvironment(simulator)
        continueAfterFailure = false
        let app = XCUIApplication()
        app.launchArguments = ["-AppleLanguages","(zh-Hant)","-AppleLocale","zh_TW"]
        app.launch()
        func button(_ title:String) -> XCUIElement {
            let item = app.buttons.matching(NSPredicate(format:"label BEGINSWITH %@",title)).firstMatch
            XCTAssertTrue(item.waitForExistence(timeout:8),title)
            return item
        }
        for choice in ["Rust Lite", "mihomo", "sing-box", "Xray-core", "自動選擇"] {
            button("代理核心").tap()
            button(choice).tap()
        }
        button("匯入節點").tap()
        XCTAssertTrue(app.secureTextFields.firstMatch.waitForExistence(timeout:6))
        button("關閉").tap()
        button("編輯規則").tap()
        button("新增規則").tap()
        let target = app.textFields["規則目標"]
        XCTAssertTrue(target.waitForExistence(timeout:5))
        target.tap()
        target.typeText("example.org")
        button("完成").tap()
        button("確認儲存").tap()
        button("編輯規則").tap()
        XCTAssertTrue(app.descendants(matching:.any).matching(NSPredicate(format:"label CONTAINS 'example.org'")).firstMatch.waitForExistence(timeout:4))
        button("關閉").tap()
        if app.tabBars.firstMatch.exists {
            app.tabBars.buttons["流量"].tap()
            XCTAssertTrue(app.staticTexts["雙向流量"].waitForExistence(timeout:5))
            app.tabBars.buttons["工具"].tap()
        }
        button("路線地圖").tap()
        XCTAssertTrue(app.navigationBars["路線地圖"].waitForExistence(timeout:5))
        button("關閉").tap()
        button("請求檢視").tap()
        XCTAssertTrue(app.navigationBars["流量檢視"].waitForExistence(timeout:5))
        #else
        throw XCTSkip("Test runs on an isolated simulator only.")
        #endif
    }

    @MainActor
    func testCancelVPNDisclosure() throws {
        #if targetEnvironment(simulator)
        continueAfterFailure = false
        let app = XCUIApplication()
        app.launchArguments = ["-AppleLanguages","(zh-Hant)","-AppleLocale","zh_TW","--ui-fixture"]
        app.launch()
        let connect = app.buttons["啟動 VPN"].firstMatch
        XCTAssertTrue(connect.waitForExistence(timeout: 8))
        connect.tap()
        let confirmation = app.buttons["vpn.confirm"]
        XCTAssertTrue(confirmation.waitForExistence(timeout: 4))
        XCTAssertTrue(app.staticTexts.matching(NSPredicate(format: "label CONTAINS 'Cloudflare'")).firstMatch.exists)
        let remember = app.switches["vpn.remember"].firstMatch
        XCTAssertTrue(remember.exists)
        XCTAssertEqual(remember.value as? String, "0")
        if !remember.isHittable { app.swipeUp() }
        remember.coordinate(withNormalizedOffset: CGVector(dx: 0.92, dy: 0.5)).tap()
        XCTAssertEqual(remember.value as? String, "1")
        app.buttons["取消"].firstMatch.tap()
        XCTAssertTrue(confirmation.waitForNonExistence(timeout: 4))
        XCTAssertTrue(connect.exists)
        XCTAssertFalse(app.alerts.firstMatch.exists)
        connect.tap()
        XCTAssertTrue(confirmation.waitForExistence(timeout: 4))
        XCTAssertEqual(remember.value as? String, "0")
        #else
        throw XCTSkip("Isolated simulators only")
        #endif
    }

    @MainActor
    func testLibraryAndPolicy() throws {
        #if targetEnvironment(simulator)
        continueAfterFailure = false
        let app = XCUIApplication()
        app.launchArguments = ["-AppleLanguages","(zh-Hant)","-AppleLocale","zh_TW","--ui-fixture"]
        app.launch()
        func button(_ label:String) -> XCUIElement {
            let button = app.buttons.matching(NSPredicate(format:"label BEGINSWITH %@",label)).firstMatch
            XCTAssertTrue(button.waitForExistence(timeout:7),label)
            return button
        }
        func capture(_ page:String) {
            let shot = XCTAttachment(screenshot:app.screenshot())
            shot.name = page
            shot.lifetime = .keepAlways
            add(shot)
        }
        button("匯入節點").tap()
        XCTAssertTrue(button("掃描 QR 碼").exists)
        XCTAssertTrue(button("從相片辨識 QR 碼").exists)
        XCTAssertTrue(button("從檔案匯入節點").exists)
        capture("Import")
        button("關閉").tap()
        button("編輯規則").tap()
        XCTAssertTrue(app.buttons["rules.blacklist"].waitForExistence(timeout:5))
        XCTAssertTrue(app.buttons["rules.whitelist"].exists)
        capture("Rules")
        app.buttons["rules.tester"].tap()
        let field = app.textFields.firstMatch
        XCTAssertTrue(field.waitForExistence(timeout:5))
        field.tap()
        field.typeText("ads.example.test")
        button("測試規則").tap()
        XCTAssertTrue(app.staticTexts["命中第 1 條自訂規則"].waitForExistence(timeout:5))
        capture("Match")
        button("完成").tap()
        button("關閉").tap()
        if app.tabBars.firstMatch.exists {app.tabBars.buttons["節點"].tap()}
        else {button("代理節點").tap()}
        XCTAssertTrue(button("批次測試").exists)
        button("加入收藏").tap()
        app.segmentedControls.buttons["收藏"].firstMatch.tap()
        XCTAssertTrue(app.staticTexts["Tokyo · Edge"].waitForExistence(timeout:4))
        XCTAssertFalse(app.staticTexts["London · City"].exists)
        capture("Library")
        button("分享節點 QR 碼").tap()
        button("了解風險並顯示").tap()
        button("立即隱藏").tap()
        button("關閉").tap()
        #else
        throw XCTSkip("Isolated simulators only")
        #endif
    }

    @MainActor
    func testQRReview() throws {
        #if targetEnvironment(simulator)
        continueAfterFailure = false
        let app = XCUIApplication()
        app.launchArguments = ["-AppleLanguages","(zh-Hant)","-AppleLocale","zh_TW","--ui-scan-qr"]
        app.launch()
        func button(_ name: String) -> XCUIElement {
            let item = app.buttons.matching(NSPredicate(format:"label BEGINSWITH %@",name)).firstMatch
            XCTAssertTrue(item.waitForExistence(timeout: 7),name)
            return item
        }
        let scan = app.buttons["import.quickScan"]
        XCTAssertTrue(scan.waitForExistence(timeout: 8))
        let addButton = button("匯入節點")
        XCTAssertLessThan(scan.frame.midX, addButton.frame.minX)
        XCTAssertLessThanOrEqual(scan.frame.midY, addButton.frame.midY + 4)
        XCTAssertLessThan(scan.frame.midX, app.frame.width * 0.35)
        let title = app.staticTexts["page.title"].firstMatch
        XCTAssertTrue(title.waitForExistence(timeout: 5))
        XCTAssertEqual(title.frame.midY, addButton.frame.midY, accuracy: 4)
        if app.tabBars.firstMatch.exists {
            XCTAssertEqual(title.frame.midX, app.frame.midX, accuracy: 3)
        }
        let header = XCTAttachment(screenshot: app.screenshot())
        header.name = "QuickScanHeader"
        header.lifetime = .keepAlways
        add(header)
        for first in [true,false] {
            if first { scan.tap() } else { app.buttons["import.scanAgain"].tap() }
            let commit = app.buttons["import.commit"]
            XCTAssertTrue(commit.waitForExistence(timeout:10))
            XCTAssertTrue(app.staticTexts["Osaka Edge"].exists)
            XCTAssertFalse(app.staticTexts.containing(NSPredicate(format:"label CONTAINS 'vless://'")).firstMatch.exists)
            let shot = XCTAttachment(screenshot: app.screenshot())
            shot.name = "QRPreview"
            shot.lifetime = .keepAlways
            if first {
                add(shot)
                button("取消預覽").tap()
                XCTAssertFalse(commit.exists)
            } else { commit.tap() }
        }
        if app.tabBars.firstMatch.exists { app.tabBars.buttons["節點"].tap() }
        else { button("代理節點").tap() }
        button("節點詳情").tap()
        XCTAssertTrue(app.navigationBars["節點詳情"].waitForExistence(timeout: 5))
        XCTAssertTrue(app.staticTexts["Osaka Edge"].exists)
        button("完成").tap()
        #else
        throw XCTSkip("Isolated simulators only")
        #endif
    }

    @MainActor
    func testNativeLinks() throws {
        #if targetEnvironment(simulator)
        continueAfterFailure = false
        let app = XCUIApplication()
        app.launchArguments = ["-AppleLanguages","(zh-Hant)","-AppleLocale","zh_TW"]
        app.launch()
        func route(_ path: String) { app.open(URL(string: "mimotrip://" + path)!) }
        route("traffic")
        XCTAssertTrue(app.staticTexts["雙向流量"].waitForExistence(timeout:6))
        route("add")
        XCTAssertTrue(app.secureTextFields.firstMatch.waitForExistence(timeout:6))
        app.buttons["關閉"].firstMatch.tap()
        route("nodes")
        XCTAssertTrue(app.staticTexts["加入第一個節點"].waitForExistence(timeout:5))
        route("tools")
        XCTAssertTrue(app.switches.matching(NSPredicate(format:"label CONTAINS '動態島'")).firstMatch.waitForExistence(timeout:5))
        let check = app.buttons.matching(NSPredicate(format:"label BEGINSWITH '出口診斷'")).firstMatch
        XCTAssertTrue(check.waitForExistence(timeout:5))
        check.tap()
        XCTAssertTrue(app.navigationBars["出口診斷"].waitForExistence(timeout:5))
        app.buttons["關閉"].firstMatch.tap()
        route("add?open=1")
        XCTAssertFalse(app.secureTextFields.firstMatch.waitForExistence(timeout:1))
        #else
        throw XCTSkip("Isolated simulators only")
        #endif
    }

    @MainActor
    func testIslandPresentation() throws {
        #if targetEnvironment(simulator)
        try XCTSkipUnless(UIDevice.current.userInterfaceIdiom == .phone &&
                          ProcessInfo.processInfo.environment["SIMULATOR_MODEL_IDENTIFIER"]?.hasPrefix("iPhone18,") == true,
                          "This gesture targets the dedicated iPhone 17 Pro simulator.")
        continueAfterFailure = false
        let app = XCUIApplication()
        app.launchArguments = ["-AppleLanguages","(zh-Hant)","-AppleLocale","zh_TW","--ui-live"]
        app.launch()
        XCTAssertTrue(app.buttons["代理核心"].waitForExistence(timeout:10))
        Thread.sleep(forTimeInterval:4)
        XCUIDevice.shared.press(.home)
        Thread.sleep(forTimeInterval:2)
        let board = XCUIApplication(bundleIdentifier:"com.apple.springboard")
        let center = board.coordinate(withNormalizedOffset: CGVector(dx:0.50, dy:0.037))
        center.press(forDuration:0.9)
        Thread.sleep(forTimeInterval:1)
        let island = XCTAttachment(screenshot:XCUIScreen.main.screenshot())
        island.name = "IslandExpanded"
        island.lifetime = .keepAlways
        add(island)
        app.activate()
        #else
        throw XCTSkip("Isolated simulator fixture only")
        #endif
    }

    @MainActor
    func testSwipeNode() throws {
        #if targetEnvironment(simulator)
        continueAfterFailure = false
        let app = XCUIApplication()
        app.launchArguments = ["-AppleLanguages","(zh-Hant)","-AppleLocale","zh_TW","--ui-fixture"]
        app.launch()
        if app.tabBars.firstMatch.exists { app.tabBars.buttons["節點"].tap() }
        else { app.buttons["代理節點"].firstMatch.tap() }
        let row = app.cells.containing(.button, identifier:"節點詳情").firstMatch
        XCTAssertTrue(row.waitForExistence(timeout:6))
        XCTAssertTrue(row.buttons["加入收藏"].exists)
        func drag(from start: CGFloat, to end: CGFloat) {
            // iPad can report a full-width cell during a split-view transition.
            // Anchor the gesture inside the visible card, outside the sidebar.
            let title = row.buttons.matching(NSPredicate(format: "label BEGINSWITH %@", "Tokyo · Edge")).firstMatch
            let share = row.buttons["分享節點 QR 碼"].firstMatch
            let left = title.frame.minX
            let right = share.frame.maxX
            let origin = app.coordinate(withNormalizedOffset: .zero)
            func position(_ fraction: CGFloat) -> XCUICoordinate {
                origin.withOffset(CGVector(dx: left + (right - left) * fraction, dy: title.frame.midY))
            }
            let from = position(start)
            let to = position(end)
            from.press(forDuration:0.05, thenDragTo:to, withVelocity:.default, thenHoldForDuration:0.1)
        }
        drag(from:0.03, to:0.99)
        XCTAssertTrue(row.buttons["取消收藏"].waitForExistence(timeout:5))
        drag(from:0.8, to:0.13)
        let edit = app.buttons["編輯節點"].firstMatch
        XCTAssertTrue(edit.waitForExistence(timeout:5))
        let image = XCTAttachment(screenshot:app.screenshot())
        image.name = "SwipeActions"
        image.lifetime = .keepAlways
        add(image)
        edit.tap()
        XCTAssertTrue(app.textFields["node.name"].waitForExistence(timeout:5))
        app.buttons["取消"].firstMatch.tap()
        drag(from:0.8, to:0.13)
        app.buttons["移除節點"].firstMatch.tap()
        let alert = app.alerts.firstMatch
        XCTAssertTrue(alert.waitForExistence(timeout:5))
        alert.buttons["取消"].tap()
        XCTAssertTrue(row.buttons["取消收藏"].waitForExistence(timeout:5))
        #else
        throw XCTSkip("Isolated simulator only")
        #endif
    }

    @MainActor
    func testEditNode() throws {
        #if targetEnvironment(simulator)
        continueAfterFailure = false
        let app = XCUIApplication()
        app.launchArguments = ["-AppleLanguages","(zh-Hant)","-AppleLocale","zh_TW","--ui-fixture"]
        app.launch()
        func button(_ title: String) -> XCUIElement {
            let item = app.buttons.matching(NSPredicate(format:"label BEGINSWITH %@", title)).firstMatch
            XCTAssertTrue(item.waitForExistence(timeout:8), title)
            return item
        }
        if app.tabBars.firstMatch.exists { app.tabBars.buttons["節點"].tap() }
        else { button("代理節點").tap() }
        button("節點詳情").tap()
        button("編輯節點").tap()
        let name = app.textFields["node.name"]
        XCTAssertTrue(name.waitForExistence(timeout:5))
        XCTAssertEqual(name.value as? String, "Tokyo · Edge")
        XCTAssertEqual(app.textFields["node.port"].value as? String, "443")
        XCTAssertFalse(app.staticTexts.containing(NSPredicate(format:"label CONTAINS 'vless://'")).firstMatch.exists)
        let image = XCTAttachment(screenshot:app.screenshot())
        image.name = "EditNode"
        image.lifetime = .keepAlways
        add(image)
        name.tap()
        name.typeText("QA")
        guard let updated = name.value as? String, updated.contains("QA") else {
            return XCTFail("The editor must retain the new name.")
        }
        button("預覽").tap()
        XCTAssertTrue(app.navigationBars["確認節點"].waitForExistence(timeout:5))
        button("返回").tap()
        XCTAssertTrue(name.waitForExistence(timeout:5))
        XCTAssertEqual(name.value as? String, updated)
        button("預覽").tap()
        button("套用變更").tap()
        XCTAssertTrue(app.staticTexts[updated].waitForExistence(timeout:5))
        button("節點詳情").tap()
        button("編輯節點").tap()
        XCTAssertTrue(name.waitForExistence(timeout:5))
        XCTAssertEqual(name.value as? String, updated)
        button("取消").tap()
        button("完成").tap()
        #else
        throw XCTSkip("Isolated simulator only")
        #endif
    }

    @MainActor
    func testManualNode() throws {
        #if targetEnvironment(simulator)
        continueAfterFailure = false
        let app = XCUIApplication()
        app.launchArguments = ["-AppleLanguages","(zh-Hant)","-AppleLocale","zh_TW","--ui-fixture"]
        app.launch()
        func button(_ label: String) -> XCUIElement {
            let button = app.buttons.matching(NSPredicate(format:"label BEGINSWITH %@", label)).firstMatch
            XCTAssertTrue(button.waitForExistence(timeout:8), label)
            return button
        }
        button("匯入節點").tap()
        button("手動新增節點").tap()
        let name = app.textFields["manual.name"]
        XCTAssertTrue(name.waitForExistence(timeout:5))
        XCTAssertEqual(app.textFields["manual.port"].value as? String, "443")
        name.tap()
        name.typeText("Manual Edge")
        let host = app.textFields["manual.host"]
        // On iPad the input is right-aligned and the form repositions above the keyboard.
        if UIDevice.current.userInterfaceIdiom == .pad { Thread.sleep(forTimeInterval: 0.6) }
        host.coordinate(withNormalizedOffset: CGVector(dx: 0.85, dy: 0.5)).tap()
        host.typeText("manual.example.test")
        let credential = app.secureTextFields["manual.credential"]
        XCTAssertTrue(credential.waitForExistence(timeout:5))
        credential.coordinate(withNormalizedOffset: CGVector(dx: 0.85, dy: 0.5)).tap()
        credential.typeText("sample")
        let next = app.buttons["manual.preview"]
        XCTAssertEqual(host.value as? String, "manual.example.test")
        if UIDevice.current.userInterfaceIdiom == .pad {
            // Switching to a secure keyboard changes the sheet's screen coordinates.
            Thread.sleep(forTimeInterval: 1)
        }
        XCTAssertTrue(next.isHittable)
        next.tap()
        let commit = app.buttons["import.commit"]
        XCTAssertTrue(commit.waitForExistence(timeout:8))
        XCTAssertTrue(app.staticTexts["Manual Edge"].exists)
        XCTAssertFalse(app.staticTexts.containing(NSPredicate(format:"label CONTAINS 'sample'")).firstMatch.exists)
        button("修改欄位").tap()
        XCTAssertTrue(name.waitForExistence(timeout:5))
        XCTAssertEqual(name.value as? String, "Manual Edge")
        let image = XCTAttachment(screenshot:app.screenshot())
        image.name = "ManualNode"
        image.lifetime = .keepAlways
        add(image)
        next.tap()
        XCTAssertTrue(commit.waitForExistence(timeout:8))
        XCTAssertTrue(commit.label.contains("加入"))
        commit.tap()
        if app.tabBars.firstMatch.exists { app.tabBars.buttons["節點"].tap() }
        else { button("代理節點").tap() }
        XCTAssertTrue(app.staticTexts["Tokyo · Edge"].waitForExistence(timeout:5))
        let search = app.textFields["搜尋節點、協定或傳輸方式"]
        search.tap()
        search.typeText("Manual")
        XCTAssertTrue(app.staticTexts["Manual Edge"].waitForExistence(timeout:5))
        #else
        throw XCTSkip("Isolated simulator only")
        #endif
    }

    @MainActor
    func testSmartGroup() throws {
        #if targetEnvironment(simulator)
        continueAfterFailure = false
        let app = XCUIApplication()
        app.launchArguments = ["-AppleLanguages","(zh-Hant)","-AppleLocale","zh_TW","--ui-fixture"]
        app.launch()
        func button(_ title: String) -> XCUIElement {
            let item = app.buttons.matching(NSPredicate(format:"label BEGINSWITH %@", title)).firstMatch
            XCTAssertTrue(item.waitForExistence(timeout:8), title)
            return item
        }
        if app.tabBars.firstMatch.exists { app.tabBars.buttons["節點"].tap() }
        else { button("代理節點").tap() }
        button("管理智慧群組").tap()
        button("新增智慧群組").tap()
        func fill(_ id: String, _ value: String) {
            let f = app.descendants(matching:.any).matching(identifier: id).firstMatch
            XCTAssertTrue(f.waitForExistence(timeout:5))
            f.tap()
            f.typeText(value)
        }
        fill("group.name","Asia")
        fill("group.include","Tokyo,Singapore")
        button("完成").tap()
        button("套用").tap()
        XCTAssertTrue(app.staticTexts["Tokyo · Edge"].waitForExistence(timeout:5))
        XCTAssertTrue(app.staticTexts["Singapore · Core"].exists)
        XCTAssertFalse(app.staticTexts["London · City"].exists)
        let image = XCTAttachment(screenshot:app.screenshot())
        image.name = "SmartGroups"
        image.lifetime = .keepAlways
        add(image)
        #else
        throw XCTSkip("Isolated simulator only")
        #endif
    }

    @MainActor
    func testKeychainSaveAndReadFailure() throws {
        #if targetEnvironment(simulator)
        continueAfterFailure = false
        let app = XCUIApplication()
        app.launchArguments = ["-AppleLanguages", "(zh-Hant)", "-AppleLocale", "zh_TW", "--ui-fixture"]
        app.launch()
        func status(_ value: String) -> XCUIElement {
            app.descendants(matching: .any).matching(
                NSPredicate(format: "identifier == %@ AND value == %@", "keychain.status", value)
            ).firstMatch
        }
        let save = app.buttons["keychain.save"].firstMatch
        XCTAssertTrue(save.waitForExistence(timeout: 8))
        XCTAssertTrue(save.isHittable)
        XCTAssertTrue(status("僅限本次使用").exists)
        save.tap()
        XCTAssertTrue(status("已儲存").waitForExistence(timeout: 5))
        XCTAssertFalse(app.alerts.firstMatch.exists)
        XCTAssertFalse(save.exists)
        if app.tabBars.firstMatch.exists { app.tabBars.buttons["工具"].tap() }
        else { app.buttons["工具與設定"].firstMatch.tap() }
        XCTAssertTrue(status("已儲存").waitForExistence(timeout: 5))
        XCTAssertFalse(save.exists)

        app.terminate()
        app.launchArguments.append("--ui-vault-unavailable")
        app.launch()
        XCTAssertTrue(status("鑰匙圈無法使用").waitForExistence(timeout: 8))
        XCTAssertFalse(save.exists)
        #else
        throw XCTSkip("Isolated simulator only")
        #endif
    }
}
