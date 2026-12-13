// Decoding for the daemon's conversation responses (DESIGN.md §4.2/§4.6):
// `conversations_search`, `conversations_show` and the
// `conversations_index` stream. The shapes are the same as the CLI's
// `conversations ... --json` output (snake_case keys, epoch seconds,
// unknown fields ignored — §4.2's forward-compat rule); the DB schema
// behind them is private to the daemon's conversations module.

import Foundation

/// One row of a `conversations_search` response
/// (`{"session_id","cwd","title","updated_at","live","last_prompt","excerpt"?}`, §4.2).
/// `title` is nullable — the folder-label fallback is the display side's job
/// (§4.6). `last_prompt` is the first line (80 chars) of the last human
/// message, null when there is none; a missing key also decodes to nil.
/// `excerpt` is present only in a search with a query whose terms occur in
/// the messages (§4.6 "search").
public struct ConversationSummary: Codable, Equatable, Identifiable, Sendable {
    public let sessionID: String
    public let cwd: String?
    public let title: String?
    public let updatedAt: Int64
    public let live: Bool
    /// Line 3 of a History row (§4.6): the last prompt the user sent.
    public let lastPrompt: String?
    /// Line 3 of the row while searching, when present (§4.6 "search
    /// scope"): the messages' text around the latest occurrence of a term.
    public let excerpt: String?

    public var id: String { sessionID }

    enum CodingKeys: String, CodingKey {
        case sessionID = "session_id"
        case cwd
        case title
        case updatedAt = "updated_at"
        case live
        case lastPrompt = "last_prompt"
        case excerpt
    }

    public init(
        sessionID: String,
        cwd: String?,
        title: String?,
        updatedAt: Int64,
        live: Bool,
        lastPrompt: String? = nil,
        excerpt: String? = nil
    ) {
        self.sessionID = sessionID
        self.cwd = cwd
        self.title = title
        self.updatedAt = updatedAt
        self.live = live
        self.lastPrompt = lastPrompt
        self.excerpt = excerpt
    }
}

/// The `conversations_search` response (`{"ok":true,"conversations":[...]}`).
public struct ConversationSearchResult: Codable, Equatable {
    public let conversations: [ConversationSummary]

    public init(conversations: [ConversationSummary]) {
        self.conversations = conversations
    }

    /// Decode one response line. Returns nil on an error response or
    /// malformed input (the caller keeps the previous list — §4.6's "a
    /// transient failure mid-typing must not wipe the list").
    public static func decode(_ jsonLine: String) -> ConversationSearchResult? {
        guard DaemonErrorResponse.message(jsonLine) == nil, let data = jsonLine.data(using: .utf8) else { return nil }
        return try? JSONDecoder().decode(ConversationSearchResult.self, from: data)
    }
}

/// One message of a `conversations_show` response
/// (`{"seq","role"("user"|"assistant"),"text"}`, §4.2). `text` is the full
/// message — truncation/folding is the display side's job (§4.6).
public struct ConversationMessage: Codable, Equatable, Identifiable {
    public let seq: Int64
    public let role: String
    public let text: String

    public var id: Int64 { seq }

    enum CodingKeys: String, CodingKey {
        case seq
        case role
        case text
    }

    public init(seq: Int64, role: String, text: String) {
        self.seq = seq
        self.role = role
        self.text = text
    }
}

/// The conversation of a `conversations_show` response
/// (`{"session_id","cwd","title","updated_at","messages":[...]}`, §4.2).
/// `updated_at` equals the `updated_at` that `search` returns for the same
/// conversation; the end marker's elapsed time comes from it (§4.6
/// "conversation pane reload"). A missing key decodes to nil and the caller
/// falls back to the search result's value.
public struct ConversationDetail: Codable, Equatable {
    public let sessionID: String
    public let cwd: String?
    public let title: String?
    public let updatedAt: Int64?
    public let messages: [ConversationMessage]

    enum CodingKeys: String, CodingKey {
        case sessionID = "session_id"
        case cwd
        case title
        case updatedAt = "updated_at"
        case messages
    }

    public init(
        sessionID: String, cwd: String?, title: String?, updatedAt: Int64? = nil,
        messages: [ConversationMessage]
    ) {
        self.sessionID = sessionID
        self.cwd = cwd
        self.title = title
        self.updatedAt = updatedAt
        self.messages = messages
    }

    public static func decode(_ jsonLine: String) -> ConversationDetail? {
        guard let data = jsonLine.data(using: .utf8) else { return nil }
        return try? JSONDecoder().decode(ConversationDetail.self, from: data)
    }
}

/// A `conversations_show` response (§4.2):
/// `{"ok":true,"conversation":{...}}`, `{"ok":true,"conversation":null}`
/// (the session id is not in the index), or anything else (an error
/// response, no answer, an unreadable line).
public enum ConversationShowResponse: Equatable {
    case conversation(ConversationDetail)
    case notInIndex
    case failed

    public static func decode(_ jsonLine: String) -> ConversationShowResponse {
        struct Body: Decodable {
            let ok: Bool
            let conversation: ConversationDetail?
        }
        guard let data = jsonLine.data(using: .utf8),
              let body = try? JSONDecoder().decode(Body.self, from: data), body.ok else { return .failed }
        return body.conversation.map(ConversationShowResponse.conversation) ?? .notInIndex
    }
}

/// One line of the `conversations_index` stream (§4.2). `start` can appear
/// more than once in a stream and counters are non-monotonic (a build owner
/// hands off to another — §4.6's relay), so a consumer must always render
/// the latest line rather than assume progress only grows.
public enum IndexProgressEvent: Equatable {
    /// `fullBuild`: the `full_build` field (§4.4) — true only for a full
    /// build; a missing key reads as false.
    case start(total: Int, fullBuild: Bool)
    case progress(done: Int, total: Int)
    case done(indexed: Int, removed: Int)
    case error(message: String)

    private struct Raw: Decodable {
        let event: String
        let total: Int?
        let done: Int?
        let indexed: Int?
        let removed: Int?
        let message: String?
        let fullBuild: Bool?

        enum CodingKeys: String, CodingKey {
            case event, total, done, indexed, removed, message
            case fullBuild = "full_build"
        }
    }

    /// Decode one NDJSON line. Returns nil for a blank or malformed line
    /// (skipped, not fatal).
    public static func decode(_ jsonLine: String) -> IndexProgressEvent? {
        let trimmed = jsonLine.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, let data = trimmed.data(using: .utf8),
              let raw = try? JSONDecoder().decode(Raw.self, from: data) else { return nil }
        switch raw.event {
        case "start":
            return .start(total: raw.total ?? 0, fullBuild: raw.fullBuild ?? false)
        case "progress":
            return .progress(done: raw.done ?? 0, total: raw.total ?? 0)
        case "done":
            return .done(indexed: raw.indexed ?? 0, removed: raw.removed ?? 0)
        case "error":
            return .error(message: raw.message ?? "")
        default:
            return nil
        }
    }
}
