import AppKit
import ShiibarCcCore
import SwiftUI
import XCTest
@testable import ShiibarCcApp

/// The IME-aware search field (§4.6/§8.38(12)): it never propagates
/// half-composed text and always propagates the commit. (NFC dispatch and
/// focus requests are covered by `MainSurfaceModelTests`.)
@MainActor
final class ConversationsSearchInputTests: XCTestCase {
    // "left-navi": NFD types hi (U+30D2) + combining dakuten (U+3099).
    // Escapes keep the source ASCII.
    private let navNFD = "\u{30EC}\u{30D5}\u{30C8}\u{30CA}\u{30D2}\u{3099}"


    func testFieldNeverPropagatesWhileComposingAndAlwaysOnCommit() {
        var bound = ""
        let binding = Binding(get: { bound }, set: { bound = $0 })
        let coordinator = ConversationsSearchField.Coordinator(text: binding)

        // The IME composing sequence: marked text active on every change.
        coordinator.handleTextChange("\u{308C}", isComposing: true)
        coordinator.handleTextChange("\u{308C}\u{3075}", isComposing: true)
        coordinator.handleTextChange(navNFD, isComposing: true)
        XCTAssertEqual(bound, "", "no dispatch while marked text is active (\u{00A7}4.6)")

        // The commit: marked text resolved, same string, must propagate.
        coordinator.handleTextChange(navNFD, isComposing: false)
        XCTAssertEqual(bound, navNFD, "the commit must always propagate")

        // Plain (non-IME) typing propagates immediately.
        coordinator.handleTextChange("plain", isComposing: false)
        XCTAssertEqual(bound, "plain")
    }

    /// §4.6: the clear button empties the field through the same handler as
    /// a keyboard edit, ends the search (`onClear`) and puts focus in the
    /// field. Built without a window: focus is checked with a spy in place
    /// of `makeFirstResponder`.
    func testClearButtonEmptiesTheFieldEndsTheSearchAndRequestsFocus() {
        var bound = ""
        var clears = 0
        let binding = Binding(get: { bound }, set: { bound = $0 })
        let field = ConversationsSearchField(
            text: binding, isEnabled: true, focusToken: 0, onClear: { clears += 1 })
        let coordinator = field.makeCoordinator()
        let view = SearchFieldView()
        view.textField.delegate = coordinator
        coordinator.view = view
        view.onTextCleared = { coordinator.textCleared() }
        var focusRequests = 0
        view.focusTextField = { requested in
            XCTAssertTrue(requested === view)
            focusRequests += 1
        }

        view.textField.stringValue = "tag"
        coordinator.handleTextChange("tag", isComposing: false)
        view.updateClearButton()
        XCTAssertEqual(bound, "tag")
        XCTAssertFalse(view.clearButton.isHidden, "shown while the field holds text")

        // A click dispatches through the application object and needs a
        // window; check the button's wiring, then run its action directly.
        let button = view.clearButton
        XCTAssertTrue(button.target === view)
        XCTAssertEqual(button.action, #selector(SearchFieldView.clearButtonPressed))
        view.clearButtonPressed()

        XCTAssertEqual(view.textField.stringValue, "")
        XCTAssertEqual(bound, "", "the empty text reaches the binding")
        XCTAssertEqual(clears, 1, "the search ends")
        XCTAssertEqual(focusRequests, 1)
        XCTAssertTrue(view.clearButton.isHidden, "hidden once the field is empty")
    }

    func testClearButtonFollowsTheEnabledState() {
        let view = SearchFieldView()
        XCTAssertTrue(view.clearButton.isHidden, "hidden while the field is empty")
        view.textField.stringValue = "tag"
        view.textField.isEnabled = false
        view.updateClearButton()
        XCTAssertTrue(view.clearButton.isHidden, "hidden while the field is disabled")
        view.textField.isEnabled = true
        view.updateClearButton()
        XCTAssertFalse(view.clearButton.isHidden)
    }

    /// §4.6 "search field": the "not yet searched" mark (↩) shows while the
    /// text is not blank and differs from the searched query, left of
    /// the clear button; it carries the tooltip and the accessibility label.
    func testUnsearchedMarkFollowsTheTextAndTheSearchedQuery() {
        let view = SearchFieldView()
        let mark = view.unsearchedMark
        XCTAssertTrue(mark.isHidden, "empty field")
        view.textField.stringValue = "   "
        view.updateClearButton()
        XCTAssertTrue(mark.isHidden, "blank text")
        view.textField.stringValue = "n"
        view.updateClearButton()
        XCTAssertFalse(mark.isHidden, "one character")
        XCTAssertFalse(view.clearButton.isHidden)
        view.textField.stringValue = "needle"
        view.updateClearButton()
        XCTAssertFalse(mark.isHidden, "not searched yet")
        view.searchedQuery = "needle"
        XCTAssertTrue(mark.isHidden, "searched")
        view.textField.stringValue = "needle more"
        view.updateClearButton()
        XCTAssertFalse(mark.isHidden, "edited after the search")
        view.textField.isEnabled = false
        view.updateClearButton()
        XCTAssertTrue(mark.isHidden, "disabled field")
        XCTAssertTrue(view.clearButton.isHidden)
        XCTAssertEqual(mark.toolTip, "Press Return to search")
        XCTAssertEqual(mark.accessibilityLabel(), "Press Return to search")
    }

    /// The mark's size follows the text size (`SurfaceScale`).
    func testUnsearchedMarkScalesWithTheTextSize() {
        let mark = SearchUnsearchedMark()
        let base = mark.intrinsicContentSize
        mark.scale = SurfaceScale(ratio: 18.0 / 13.0)
        let large = mark.intrinsicContentSize
        XCTAssertGreaterThan(large.width, base.width)
        XCTAssertGreaterThan(large.height, base.height)
        XCTAssertEqual(SurfaceScale.base.unsearchedMarkFont, 10.5)
        XCTAssertEqual(SurfaceScale.base.unsearchedMarkVerticalPadding, 2)
        XCTAssertEqual(SurfaceScale.base.unsearchedMarkHorizontalPadding, 4)
    }

    func testClearButtonNeverTakesKeyboardFocus() {
        let button = SearchFieldView().clearButton
        XCTAssertTrue(button.refusesFirstResponder)
        XCTAssertFalse(button.acceptsFirstResponder)
        XCTAssertFalse(button.canBecomeKeyView)
        XCTAssertEqual(button.toolTip, "Clear")
        XCTAssertEqual(button.accessibilityLabel(), "Clear search")
    }
}
