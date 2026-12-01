import AppKit
import ShiibarCcCore
import WebKit
import XCTest
@testable import ConversationsWebPaneKit

/// Links and the `Show full message` / `Show less` buttons are the user's
/// accent color as macOS resolves it for the pane's appearance (DESIGN.md
/// §4.6, §9). A change of the accent color reaches the open page without a
/// reload, so the scroll position and the expanded messages stay. The
/// accent color is injected: no test reads or changes the machine's setting.
final class WebPaneAccentColorTests: XCTestCase {
    /// A dynamic color with distinct light and dark values, like the
    /// system's catalog colors.
    private static let lightAccent = NSColor(srgbRed: 1, green: 0, blue: 0, alpha: 1)
    private static let darkAccent = NSColor(srgbRed: 0, green: 0, blue: 1, alpha: 1)
    private static let dynamicAccent = NSColor(name: nil) { appearance in
        appearance.bestMatch(from: [.darkAqua, .aqua]) == .darkAqua ? darkAccent : lightAccent
    }

    /// Long enough to fold (over 500 rendered characters), with a link.
    private static let longText = "See [the guide](https://example.invalid/guide) first.\n\n"
        + (0..<12).map { "Paragraph \($0) with enough words to make the message long and fold it." }
        .joined(separator: "\n\n")

    private func conversation() -> [ConversationMessage] {
        var messages: [ConversationMessage] = []
        for index in 0..<8 {
            messages.append(ConversationMessage(seq: Int64(index * 2 + 1), role: "user", text: "request \(index)"))
            messages.append(ConversationMessage(seq: Int64(index * 2 + 2), role: "assistant", text: Self.longText))
        }
        return messages
    }

    @MainActor
    private func makeController(accent: NSColor) -> WebPaneController {
        let controller = WebPaneController()
        controller.openExternalURL = { XCTFail("no test may open a URL: \($0)") }
        controller.pasteboard = NSPasteboard(name: NSPasteboard.Name("cc.shiibar.tests." + UUID().uuidString))
        controller.accentColor = { accent }
        controller.webView.appearance = NSAppearance(named: .aqua)
        controller.webView.frame = NSRect(x: 0, y: 0, width: 720, height: 400)
        return controller
    }

    @MainActor
    private func loadAndWait(_ controller: WebPaneController, dark: Bool = false) {
        let messages = conversation()
        waitForRender(of: controller) {
            controller.setDarkTheme(dark)
            controller.load(
                messages: messages,
                rendered: messages.map { RenderedMessage(role: $0.role, text: $0.text) },
                anchorSeq: nil
            )
        }
    }

    @MainActor
    private func evaluate(_ script: String, in controller: WebPaneController) -> Any? {
        var output: Any?
        let done = expectation(description: "js evaluated")
        controller.webView.evaluateJavaScript(script) { result, error in
            XCTAssertNil(error, "evaluateJavaScript failed: \(String(describing: error))")
            output = result
            done.fulfill()
        }
        wait(for: [done], timeout: 10)
        return output
    }

    @MainActor
    private func color(of selector: String, in controller: WebPaneController) -> String? {
        evaluate("getComputedStyle(document.querySelector('\(selector)')).color", in: controller) as? String
    }

    @MainActor
    func testCSSColorResolvesTheColorForTheAppearance() throws {
        let light = try XCTUnwrap(NSAppearance(named: .aqua))
        let dark = try XCTUnwrap(NSAppearance(named: .darkAqua))
        XCTAssertEqual(WebPaneController.cssColor(Self.dynamicAccent, appearance: light), "#ff0000")
        XCTAssertEqual(WebPaneController.cssColor(Self.dynamicAccent, appearance: dark), "#0000ff")
        let mid = NSColor(srgbRed: 0.2, green: 0.5, blue: 0.8, alpha: 1)
        XCTAssertEqual(WebPaneController.cssColor(mid, appearance: light), "#3380cc")
    }

    /// A color outside sRGB (a wide-gamut component) clamps to the nearest
    /// sRGB byte instead of producing an invalid hex digit.
    @MainActor
    func testCSSColorClampsComponentsOutsideSRGB() throws {
        let light = try XCTUnwrap(NSAppearance(named: .aqua))
        let wide = NSColor(displayP3Red: 1, green: 0, blue: 0, alpha: 1)
        let css = try XCTUnwrap(WebPaneController.cssColor(wide, appearance: light))
        XCTAssertTrue(css.hasPrefix("#ff"), css)
        XCTAssertEqual(css.count, 7, css)
    }

    @MainActor
    func testLinksAndFoldButtonsUseTheAccentColorForEachAppearance() {
        let controller = makeController(accent: Self.dynamicAccent)
        loadAndWait(controller)
        XCTAssertEqual(color(of: ".body a", in: controller), "rgb(255, 0, 0)")
        XCTAssertEqual(color(of: ".expand", in: controller), "rgb(255, 0, 0)")

        // The app's Appearance override and the system's light/dark both
        // reach the web view as its effective appearance.
        controller.webView.appearance = NSAppearance(named: .darkAqua)
        controller.setDarkTheme(true)
        XCTAssertEqual(color(of: ".body a", in: controller), "rgb(0, 0, 255)")
        XCTAssertEqual(color(of: ".expand", in: controller), "rgb(0, 0, 255)")
    }

    @MainActor
    func testAppearanceChangeAloneRefreshesTheAccentColor() {
        let controller = makeController(accent: Self.dynamicAccent)
        loadAndWait(controller)
        controller.webView.appearance = NSAppearance(named: .darkAqua)
        XCTAssertEqual(color(of: ".body a", in: controller), "rgb(0, 0, 255)")
    }

    @MainActor
    func testAccentChangeReachesTheOpenPageWithoutAReload() {
        var accent = NSColor(srgbRed: 1, green: 0, blue: 0, alpha: 1)
        let controller = makeController(accent: accent)
        controller.accentColor = { accent }
        loadAndWait(controller)

        // Expand the second message's fold and scroll into the middle.
        _ = evaluate("document.querySelectorAll('.expand')[1].click(); 0", in: controller)
        _ = evaluate("document.getElementById('doc').scrollTop = 600; 0", in: controller)
        let lessBefore = evaluate("document.querySelectorAll('.expand')[1].textContent", in: controller) as? String
        XCTAssertEqual(lessBefore, "Show less")
        let topBefore = evaluate("document.getElementById('doc').scrollTop", in: controller) as? Double
        XCTAssertEqual(topBefore, 600)

        var rerendered = false
        controller.onRendered = { _ in rerendered = true }
        accent = NSColor(srgbRed: 0, green: 0.5, blue: 0, alpha: 1)
        NotificationCenter.default.post(name: NSColor.systemColorsDidChangeNotification, object: nil)

        XCTAssertEqual(color(of: ".body a", in: controller), "rgb(0, 128, 0)")
        XCTAssertEqual(color(of: ".expand", in: controller), "rgb(0, 128, 0)")
        XCTAssertEqual(evaluate("document.getElementById('doc').scrollTop", in: controller) as? Double, 600)
        XCTAssertEqual(
            evaluate("document.querySelectorAll('.expand')[1].textContent", in: controller) as? String, "Show less"
        )
        XCTAssertFalse(rerendered, "an accent change must not reload the conversation")
    }

    @MainActor
    func testAccentColorReplaysAfterProcessTermination() {
        let controller = makeController(accent: NSColor(srgbRed: 0, green: 0.5, blue: 0, alpha: 1))
        loadAndWait(controller)
        let reRender = renderExpectation(description: "re-render after recovery")
        controller.onRendered = { _ in reRender.fulfill() }
        controller.webView.navigationDelegate?.webViewWebContentProcessDidTerminate?(controller.webView)
        wait(for: [reRender], timeout: 20)
        XCTAssertEqual(color(of: ".body a", in: controller), "rgb(0, 128, 0)")
    }
}
