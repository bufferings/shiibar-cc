// The requests the app sends to shiibar-ccd (DESIGN.md §4.2) and the
// decoding of their responses. Every operation of the app is one of these
// requests: the app never runs the `shiibar-cc` CLI. The socket I/O, the
// timeouts' enforcement and the failure logging live in the app layer
// (`DaemonRequester`); this file is the pure part — the request lines, the
// timeout of each request, and the response shapes.

import Foundation

/// One request to the daemon (§4.2). `conversationsIndex` is answered with
/// a stream of lines; every other request with one line.
public enum DaemonRequest: Equatable, Sendable {
    case info
    case shutdown
    case seen(target: String)
    case reconcile
    case focus(target: String)
    case openResumeWindow(cwd: String, sessionID: String, terminal: String, fork: Bool)
    case doctor
    case conversationsSearch(query: String)
    case conversationsShow(sessionID: String)
    case conversationsIndex
    /// The starred and archived lists (§4.2).
    case marks
    /// A change to the stars or the archive (§4.2).
    case mark(MarkChange)

    /// The `cmd` value, also the name failures are logged under.
    public var command: String {
        switch self {
        case .info: return "info"
        case .shutdown: return "shutdown"
        case .seen: return "seen"
        case .reconcile: return "reconcile"
        case .focus: return "focus"
        case .openResumeWindow: return "open_resume_window"
        case .doctor: return "doctor"
        case .conversationsSearch: return "conversations_search"
        case .conversationsShow: return "conversations_show"
        case .conversationsIndex: return "conversations_index"
        case .marks: return "marks"
        case .mark(.star): return "star"
        case .mark(.unstar): return "unstar"
        case .mark(.archive): return "archive"
        case .mark(.unarchive): return "unarchive"
        }
    }

    /// Whether the daemon answers with a stream of lines, closing the
    /// connection after the last one (§4.2).
    public var isStream: Bool { self == .conversationsIndex }

    /// The most time the app waits for the whole answer, from the connect;
    /// nil = no limit (the wait ends when the daemon answers or the
    /// connection ends).
    /// - `info` / `shutdown`: 1.5 seconds. The version check and Quit must
    ///   not hang on a daemon that does not answer (§4.5).
    /// - `seen`: 5 seconds. The daemon applies it at once.
    /// - `focus` / `open_resume_window`: 120 seconds. The terminal can hold
    ///   the AppleScript on an Automation permission prompt the user has to
    ///   answer first.
    /// - `doctor`: 60 seconds. It probes every running terminal the same
    ///   way.
    /// - `conversations_show`: 30 seconds. A DB read with no catch-up; the
    ///   SQLite busy timeout is 5 seconds (§9).
    /// - `marks`, `unstar`, `unarchive`: 5 seconds, like `seen`.
    /// - `reconcile`, `conversations_search`, `conversations_index`, `star`,
    ///   `archive`: no limit. They wait for a gather or for
    ///   an index catch-up, and a first full build can take minutes (§4.6).
    public var timeoutSeconds: Double? {
        switch self {
        case .info, .shutdown: return 1.5
        case .seen, .marks, .mark(.unstar), .mark(.unarchive): return 5
        case .focus, .openResumeWindow: return 120
        case .doctor: return 60
        case .conversationsShow: return 30
        case .reconcile, .conversationsSearch, .conversationsIndex, .mark(.star), .mark(.archive):
            return nil
        }
    }

    /// The request line, newline-terminated (§4.2).
    public var jsonLine: String {
        var body: Body
        switch self {
        case .seen(let target), .focus(let target):
            body = Body(cmd: command, target: target)
        case .openResumeWindow(let cwd, let sessionID, let terminal, let fork):
            body = Body(cmd: command, cwd: cwd, sessionID: sessionID, terminal: terminal, fork: fork)
        case .conversationsSearch(let query):
            body = Body(cmd: command, query: query)
        case .conversationsShow(let sessionID):
            body = Body(cmd: command, sessionID: sessionID)
        case .info, .shutdown, .reconcile, .doctor, .conversationsIndex, .marks:
            body = Body(cmd: command)
        case .mark(.star(let sessionID, let position)):
            body = Body(cmd: command, sessionID: sessionID)
            body.position = Position(position)
        case .mark(.unstar(let sessionID)), .mark(.archive(let sessionID)), .mark(.unarchive(let sessionID)):
            body = Body(cmd: command, sessionID: sessionID)
        }
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.sortedKeys, .withoutEscapingSlashes]
        // Encoding plain strings and a Bool cannot fail.
        let data = (try? encoder.encode(body)) ?? Data()
        return String(decoding: data, as: UTF8.self) + "\n"
    }

    /// The wire fields; nil fields are left out of the line.
    private struct Body: Encodable {
        var cmd: String
        var target: String?
        var cwd: String?
        var sessionID: String?
        var terminal: String?
        var fork: Bool?
        var query: String?
        var position: Position?

        init(cmd: String, target: String? = nil, cwd: String? = nil, sessionID: String? = nil,
             terminal: String? = nil, fork: Bool? = nil, query: String? = nil) {
            self.cmd = cmd
            self.target = target
            self.cwd = cwd
            self.sessionID = sessionID
            self.terminal = terminal
            self.fork = fork
            self.query = query
        }

        enum CodingKeys: String, CodingKey {
            case cmd, target, cwd, terminal, fork, query, position
            case sessionID = "session_id"
        }
    }

    /// `star`'s `position`: `"top"`, `"bottom"` or `{"before":"<session_id>"}`.
    private enum Position: Encodable {
        case edge(String)
        case before(String)

        init(_ position: StarPosition) {
            switch position {
            case .top: self = .edge("top")
            case .bottom: self = .edge("bottom")
            case .before(let sessionID): self = .before(sessionID)
            }
        }

        private enum CodingKeys: String, CodingKey { case before }

        func encode(to encoder: Encoder) throws {
            switch self {
            case .edge(let name):
                var container = encoder.singleValueContainer()
                try container.encode(name)
            case .before(let sessionID):
                var container = encoder.container(keyedBy: CodingKeys.self)
                try container.encode(sessionID, forKey: .before)
            }
        }
    }
}

/// The answer to `marks` (§4.2): `{"ok":true,"starred":[...],"archived":[...]}`.
public enum MarksResponse {
    /// The lists; nil for an error response or a line that is not a `marks`
    /// answer.
    public static func decode(_ line: String) -> (starred: [String], archived: [String])? {
        struct Body: Decodable {
            let ok: Bool
            let starred: [String]
            let archived: [String]
        }
        guard let data = line.data(using: .utf8),
              let body = try? JSONDecoder().decode(Body.self, from: data), body.ok else { return nil }
        return (body.starred, body.archived)
    }
}

/// The error response every request can get (`{"ok":false,"error":"..."}`,
/// §4.2).
public enum DaemonErrorResponse {
    /// The `error` of an error response; nil for any other line.
    public static func message(_ line: String) -> String? {
        struct Body: Decodable {
            let ok: Bool
            let error: String?
        }
        guard let data = line.data(using: .utf8),
              let body = try? JSONDecoder().decode(Body.self, from: data), !body.ok else { return nil }
        return body.error ?? ""
    }
}

/// The result of a `focus` request (§4.2): `{"ok":true,"focus":...,"message":...}`.
public enum FocusResult: String, Equatable, Sendable {
    case focused
    case notFound = "not_found"
    case notJumpable = "not_jumpable"
    case permissionDenied = "permission_denied"

    /// nil for an error response or a line that is not a `focus` response.
    public static func decode(_ line: String) -> FocusResult? {
        struct Body: Decodable {
            let ok: Bool
            let focus: String
        }
        guard let data = line.data(using: .utf8),
              let body = try? JSONDecoder().decode(Body.self, from: data), body.ok else { return nil }
        return FocusResult(rawValue: body.focus)
    }
}

/// The result of an `open_resume_window` request (§4.2):
/// `{"ok":true,"resume":...,"message":...}`.
public enum ResumeWindowResult: String, Equatable, Sendable {
    case opened
    case permissionDenied = "permission_denied"

    /// nil for an error response or a line that is not an
    /// `open_resume_window` response.
    public static func decode(_ line: String) -> ResumeWindowResult? {
        struct Body: Decodable {
            let ok: Bool
            let resume: String
        }
        guard let data = line.data(using: .utf8),
              let body = try? JSONDecoder().decode(Body.self, from: data), body.ok else { return nil }
        return ResumeWindowResult(rawValue: body.resume)
    }
}

/// The acknowledgement of `seen` and `shutdown` (`{"ok":true}`, §4.2).
public enum AckResponse {
    public static func isAck(_ line: String) -> Bool {
        struct Body: Decodable {
            let ok: Bool
        }
        guard let data = line.data(using: .utf8),
              let body = try? JSONDecoder().decode(Body.self, from: data) else { return false }
        return body.ok
    }
}

/// How a row verb's request ended, as the row verbs' outcome rules read it
/// (§4.5 "action buttons", §4.6 "Resume and Branch" / "Jump").
public enum RowVerbResult: Equatable, Sendable {
    /// `focus` focused the tab, or `open_resume_window` opened the window.
    case succeeded
    /// `focus` found no tab for the target (`not_found`), or the target has
    /// no tab to jump to (`not_jumpable`).
    case notFound
    /// The Automation (TCC) permission was denied.
    case permissionDenied
    /// An error response, no answer, or an unreadable answer.
    case failed

    public init(focus: FocusResult?) {
        switch focus {
        case .focused: self = .succeeded
        case .notFound, .notJumpable: self = .notFound
        case .permissionDenied: self = .permissionDenied
        case nil: self = .failed
        }
    }

    public init(resume: ResumeWindowResult?) {
        switch resume {
        case .opened: self = .succeeded
        case .permissionDenied: self = .permissionDenied
        case nil: self = .failed
        }
    }
}
