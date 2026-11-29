import XCTest
@testable import ShiibarCcCore

final class ConversationsWireTests: XCTestCase {
    func testDecodeSearchResultWithNullTitleAndCwd() {
        let line = """
        {"conversations":[{"session_id":"abc","cwd":"/Users/example/blog","title":"Intro draft","updated_at":1700000000,"live":false},{"session_id":"def","cwd":null,"title":null,"updated_at":1700000100,"live":true}]}
        """
        let result = ConversationSearchResult.decode(line)
        XCTAssertEqual(result?.conversations.count, 2)
        XCTAssertEqual(result?.conversations[0].sessionID, "abc")
        XCTAssertEqual(result?.conversations[0].cwd, "/Users/example/blog")
        XCTAssertEqual(result?.conversations[0].title, "Intro draft")
        XCTAssertEqual(result?.conversations[0].updatedAt, 1_700_000_000)
        XCTAssertEqual(result?.conversations[0].live, false)
        XCTAssertNil(result?.conversations[1].cwd)
        XCTAssertNil(result?.conversations[1].title)
        XCTAssertEqual(result?.conversations[1].live, true)
    }

    func testDecodeSearchIgnoresUnknownFields() {
        // §4.2 forward-compat: unknown fields are ignored.
        let line = """
        {"conversations":[{"session_id":"abc","cwd":null,"title":null,"updated_at":1,"live":false,"future_field":42}],"extra":true}
        """
        let result = ConversationSearchResult.decode(line)
        XCTAssertEqual(result?.conversations.first?.sessionID, "abc")
    }

    func testDecodeMalformedSearchLineReturnsNil() {
        XCTAssertNil(ConversationSearchResult.decode("not json"))
        XCTAssertNil(ConversationSearchResult.decode(""))
    }

    func testDecodeShowResult() {
        let line = """
        {"session_id":"abc","cwd":"/Users/example/blog","title":"T","messages":[{"seq":0,"role":"user","text":"hi"},{"seq":1,"role":"assistant","text":"hello"}]}
        """
        let detail = ConversationDetail.decode(line)
        XCTAssertEqual(detail?.sessionID, "abc")
        XCTAssertEqual(detail?.messages.count, 2)
        XCTAssertEqual(detail?.messages[0].role, "user")
        XCTAssertEqual(detail?.messages[1].text, "hello")
        XCTAssertEqual(detail?.messages[1].seq, 1)
    }

    func testDecodeIndexProgressEvents() {
        XCTAssertEqual(
            IndexProgressEvent.decode("{\"event\":\"start\",\"total\":4200,\"full_build\":true}"),
            .start(total: 4200, fullBuild: true)
        )
        XCTAssertEqual(
            IndexProgressEvent.decode("{\"event\":\"start\",\"total\":3,\"full_build\":false}"),
            .start(total: 3, fullBuild: false)
        )
        // A missing full_build key reads as an incremental run (§4.4).
        XCTAssertEqual(IndexProgressEvent.decode("{\"event\":\"start\",\"total\":4200}"), .start(total: 4200, fullBuild: false))
        XCTAssertEqual(
            IndexProgressEvent.decode("{\"event\":\"progress\",\"done\":340,\"total\":4200}"),
            .progress(done: 340, total: 4200)
        )
        XCTAssertEqual(
            IndexProgressEvent.decode("{\"event\":\"done\",\"indexed\":10,\"removed\":2}"),
            .done(indexed: 10, removed: 2)
        )
        XCTAssertEqual(
            IndexProgressEvent.decode("{\"event\":\"error\",\"message\":\"boom\"}"),
            .error(message: "boom")
        )
    }

    func testDecodeIndexProgressSkipsBlankAndUnknown() {
        XCTAssertNil(IndexProgressEvent.decode(""))
        XCTAssertNil(IndexProgressEvent.decode("   "))
        XCTAssertNil(IndexProgressEvent.decode("{\"event\":\"future\"}"))
        XCTAssertNil(IndexProgressEvent.decode("garbage"))
    }

    // MARK: - Daemon responses (§4.2)

    func testDecodeSearchResponseEnvelope() {
        let line = #"{"ok":true,"conversations":[{"session_id":"abc","cwd":"/Users/example/blog","title":"t","updated_at":1,"live":false,"last_prompt":"p"}]}"#
        XCTAssertEqual(ConversationSearchResult.decode(line)?.conversations.map(\.sessionID), ["abc"])
        XCTAssertEqual(ConversationSearchResult.decode(#"{"ok":true,"conversations":[]}"#)?.conversations, [])
    }

    func testDecodeSearchErrorResponseReturnsNil() {
        XCTAssertNil(ConversationSearchResult.decode(#"{"ok":false,"error":"query too short (minimum 2 characters)"}"#))
    }

    func testDecodeShowResponse() {
        let line = #"{"ok":true,"conversation":{"session_id":"s1","cwd":"/Users/example/demo","title":"t","updated_at":9,"messages":[{"seq":0,"role":"user","text":"hello"}]}}"#
        guard case .conversation(let detail) = ConversationShowResponse.decode(line) else {
            return XCTFail("expected a conversation")
        }
        XCTAssertEqual(detail.sessionID, "s1")
        XCTAssertEqual(detail.updatedAt, 9)
        XCTAssertEqual(detail.messages, [ConversationMessage(seq: 0, role: "user", text: "hello")])
    }

    func testDecodeShowResponseWithNullConversationIsNotInIndex() {
        XCTAssertEqual(ConversationShowResponse.decode(#"{"ok":true,"conversation":null}"#), .notInIndex)
    }

    func testDecodeShowErrorOrMalformedResponseIsFailed() {
        XCTAssertEqual(ConversationShowResponse.decode(#"{"ok":false,"error":"no such table"}"#), .failed)
        XCTAssertEqual(ConversationShowResponse.decode("not json"), .failed)
        XCTAssertEqual(ConversationShowResponse.decode(#"{"ok":true,"conversation":{"session_id":1}}"#), .failed)
    }

    /// The `conversations_index` stream's lines have the same shape as the
    /// CLI's `index --json` lines; an error response line is not an event.
    func testIndexStreamLines() {
        XCTAssertEqual(IndexProgressEvent.decode(#"{"event":"start","total":3,"full_build":true}"#),
                       .start(total: 3, fullBuild: true))
        XCTAssertEqual(IndexProgressEvent.decode(#"{"event":"error","message":"the index build failed: boom"}"#),
                       .error(message: "the index build failed: boom"))
        XCTAssertNil(IndexProgressEvent.decode(#"{"ok":false,"error":"invalid request"}"#))
    }
}
