import XCTest
@testable import ShiibarCcCore

/// Pins the Conversations tunables to DESIGN.md §9.
final class ConversationsConstantsTests: XCTestCase {
    func testMessageFoldLimitMatchesSpec() {
        // §9: fold a message longer than 500 characters.
        XCTAssertEqual(ConversationsConstants.messageFoldCharacterLimit, 500)
    }
}
