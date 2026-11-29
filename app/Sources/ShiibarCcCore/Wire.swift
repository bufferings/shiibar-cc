// Wire types mirroring the shiibar-ccd protocol (DESIGN.md §4.2). This is a
// hand-written Swift mirror of `shiibar-cc-proto` (Rust crates aren't shared
// with the Swift app, DESIGN.md §8.5 — NDJSON itself is the stable boundary).
//
// Forward compatibility rule (§4.2): a client must ignore unknown `event` /
// `status` / fields rather than fail the whole line. Every enum below has an
// `unknown` case reached only via a custom `Decodable` implementation (never
// producing a decode error for a value it doesn't recognize).

import Foundation

/// Agent status (§3.1): `idle` / `working` / `waiting`. `.unknown` is the
/// forward-compat fallback for a status string this build doesn't
/// recognize; shiibar-ccd itself never emits it.
public enum AgentStatus: String, Equatable, Sendable {
    case idle
    case working
    case waiting
    case unknown
}

extension AgentStatus: Decodable {
    public init(from decoder: Decoder) throws {
        let raw = try decoder.singleValueContainer().decode(String.self)
        self = AgentStatus(rawValue: raw) ?? .unknown
    }
}

extension AgentStatus: Encodable {
    public func encode(to encoder: Encoder) throws {
        var container = encoder.singleValueContainer()
        try container.encode(rawValue)
    }
}

/// Why an entry was deleted (§3.6, §4.2). `.unknown` is both the
/// `#[serde(other)]`-equivalent fallback for a reason string this build
/// doesn't recognize, and what a pre-M4 daemon's `agent_removed` (no
/// `reason` field at all) decodes to. Per §4.2, `.unknown` is treated the
/// same as `.remove` by consumers (see `NotificationCleanupRule`).
public enum RemovalReason: String, Equatable, Sendable {
    case sessionEnd = "session_end"
    case stale
    case remove
    case prune
    /// The daemon moved the entry to a new target (§3.6 "merging by pid"):
    /// not a removal. The event carries the new target in `to`, and a
    /// `status_changed` for that target follows right after it (§4.2).
    case rekey
    case unknown
}

extension RemovalReason: Decodable {
    public init(from decoder: Decoder) throws {
        let raw = try decoder.singleValueContainer().decode(String.self)
        self = RemovalReason(rawValue: raw) ?? .unknown
    }
}

/// A single agent entry as seen over the wire (§4.2 `list` / `snapshot` /
/// `status_changed`).
public struct Agent: Equatable, Decodable, Sendable {
    public let target: String
    public let status: AgentStatus
    public let unreviewed: Bool
    public let sessionId: String
    public let cwd: String
    public let task: String?
    public let message: String?
    /// Last assistant reply as of the most recent completion (§3.6),
    /// truncated to 200 chars (§9). `nil` while `working`, or before any
    /// completion has happened yet.
    public let lastAssistantMessage: String?
    /// Epoch seconds this entry was first registered (§3.6). Immutable
    /// after creation — the sort key of the Running section (§4.5:
    /// `created_at` descending). Forward-compatible addition (M5 T9): missing on the
    /// wire (older daemon) decodes to 0, same as the daemon's own
    /// `#[serde(default)]`.
    public let createdAt: Int64
    /// Epoch seconds of the last hook report for this target (§3.6). NOT
    /// bumped by reconcile or the stale sweep. No UI consumes it — it stays
    /// on the wire as a record (§8.31; the sort mode that keyed on it was
    /// removed). Same forward-compat default-to-0 rule as `createdAt`.
    public let lastReportAt: Int64
    public let since: Int64
    public let lastSeen: Int64

    /// The same entry under another target: the app's view of a `rekey`
    /// (§4.2), where the daemon changes only the entry's target and keeps
    /// every other attribute.
    public func withTarget(_ newTarget: String) -> Agent {
        Agent(
            target: newTarget, status: status, unreviewed: unreviewed, sessionId: sessionId, cwd: cwd,
            task: task, message: message, lastAssistantMessage: lastAssistantMessage, createdAt: createdAt,
            lastReportAt: lastReportAt, since: since, lastSeen: lastSeen)
    }

    private enum CodingKeys: String, CodingKey {
        case target, status, unreviewed
        case sessionId = "session_id"
        case cwd, task, message
        case lastAssistantMessage = "last_assistant_message"
        case createdAt = "created_at"
        case lastReportAt = "last_report_at"
        case since
        case lastSeen = "last_seen"
    }

    public init(
        target: String,
        status: AgentStatus,
        unreviewed: Bool,
        sessionId: String,
        cwd: String,
        task: String?,
        message: String?,
        lastAssistantMessage: String? = nil,
        createdAt: Int64 = 0,
        lastReportAt: Int64 = 0,
        since: Int64,
        lastSeen: Int64
    ) {
        self.target = target
        self.status = status
        self.unreviewed = unreviewed
        self.sessionId = sessionId
        self.cwd = cwd
        self.task = task
        self.message = message
        self.lastAssistantMessage = lastAssistantMessage
        self.createdAt = createdAt
        self.lastReportAt = lastReportAt
        self.since = since
        self.lastSeen = lastSeen
    }

    public init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        target = try container.decode(String.self, forKey: .target)
        status = try container.decode(AgentStatus.self, forKey: .status)
        unreviewed = try container.decode(Bool.self, forKey: .unreviewed)
        sessionId = try container.decode(String.self, forKey: .sessionId)
        cwd = try container.decode(String.self, forKey: .cwd)
        task = try container.decodeIfPresent(String.self, forKey: .task)
        message = try container.decodeIfPresent(String.self, forKey: .message)
        lastAssistantMessage = try container.decodeIfPresent(String.self, forKey: .lastAssistantMessage)
        createdAt = try container.decodeIfPresent(Int64.self, forKey: .createdAt) ?? 0
        lastReportAt = try container.decodeIfPresent(Int64.self, forKey: .lastReportAt) ?? 0
        since = try container.decode(Int64.self, forKey: .since)
        lastSeen = try container.decode(Int64.self, forKey: .lastSeen)
    }
}

/// The daemon's reconcile status (§4.2 "running reconcile"): the result of
/// the last completed reconcile round, carried by the `snapshot`, the
/// `reconcile_status` event and the `reconcile` response.
public struct ReconcileStatus: Equatable, Decodable, Sendable {
    /// Every terminal scan of the round was complete.
    public let complete: Bool
    /// Target prefixes (`iterm2` / `apple-terminal` / `ghostty`) of the
    /// terminals whose Automation (TCC) permission was denied in the round.
    public let permissionDenied: [String]
    /// Why the round's gather failed; nil for every other round.
    public let error: String?
    public let finishedAt: Int64

    public init(complete: Bool, permissionDenied: [String], error: String?, finishedAt: Int64) {
        self.complete = complete
        self.permissionDenied = permissionDenied
        self.error = error
        self.finishedAt = finishedAt
    }

    private enum CodingKeys: String, CodingKey {
        case complete
        case permissionDenied = "permission_denied"
        case error
        case finishedAt = "finished_at"
    }

    public init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        complete = try container.decode(Bool.self, forKey: .complete)
        permissionDenied = try container.decodeIfPresent([String].self, forKey: .permissionDenied) ?? []
        error = try container.decodeIfPresent(String.self, forKey: .error)
        finishedAt = try container.decodeIfPresent(Int64.self, forKey: .finishedAt) ?? 0
    }
}

/// The response to `{"cmd":"reconcile"}` (§4.2): `ok` stays true for a
/// round whose gather failed (the failure is `reconcile.error`).
public enum ReconcileResponse {
    /// The status in a response line, nil for an error response
    /// (`"ok":false`) or a line that is not a reconcile response.
    public static func parse(_ line: Data) -> ReconcileStatus? {
        struct Body: Decodable {
            let ok: Bool
            let reconcile: ReconcileStatus?
        }
        guard let body = try? JSONDecoder().decode(Body.self, from: line), body.ok else { return nil }
        return body.reconcile
    }
}

/// Events pushed on a `subscribe` connection (§4.2). `.unknown` is the
/// forward-compat fallback for an `event` value this build doesn't
/// recognize (a future daemon version).
public enum SubscribeEvent: Equatable {
    /// `reconcile` is nil while no reconcile round has completed (the field
    /// is `null` or missing on the wire).
    /// `marks` is the starred and archived lists (§4.2); a missing or
    /// unreadable value reads as both lists empty.
    case snapshot(agents: [Agent], reconcile: ReconcileStatus?, marks: MarkLists = MarkLists())
    case statusChanged(agent: Agent)
    /// `to` is the new target of a `rekey` (§4.2); nil for every other
    /// reason.
    case agentRemoved(target: String, reason: RemovalReason, to: String? = nil)
    /// A reconcile round completed with an outcome different from the
    /// previous round's (§4.2).
    case reconcileStatus(ReconcileStatus)
    /// The starred or archived list changed; both lists in full (§4.2).
    case marksChanged(MarkLists)
    case unknown
}

/// The daemon's starred list (in the user's order) and archived list
/// (newest archive first) — §4.2.
public struct MarkLists: Equatable, Decodable, Sendable {
    public let starred: [String]
    public let archived: [String]

    public init(starred: [String] = [], archived: [String] = []) {
        self.starred = starred
        self.archived = archived
    }

    private enum CodingKeys: String, CodingKey { case starred, archived }

    public init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        starred = try container.decodeIfPresent([String].self, forKey: .starred) ?? []
        archived = try container.decodeIfPresent([String].self, forKey: .archived) ?? []
    }
}

extension SubscribeEvent: Decodable {
    private enum CodingKeys: String, CodingKey {
        case event, agents, agent, target, reason, to, reconcile, marks
    }

    public init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        let event = try container.decode(String.self, forKey: .event)
        switch event {
        case "snapshot":
            // A `reconcile` this build cannot read counts as no completed
            // round rather than failing the whole snapshot (§4.2 forward
            // compatibility).
            let reconcile = (try? container.decodeIfPresent(ReconcileStatus.self, forKey: .reconcile)) ?? nil
            let marks = (try? container.decodeIfPresent(MarkLists.self, forKey: .marks)) ?? nil
            self = .snapshot(
                agents: try container.decode([Agent].self, forKey: .agents), reconcile: reconcile,
                marks: marks ?? MarkLists())
        case "marks_changed":
            self = .marksChanged(try MarkLists(from: decoder))
        case "reconcile_status":
            self = .reconcileStatus(try container.decode(ReconcileStatus.self, forKey: .reconcile))
        case "status_changed":
            self = .statusChanged(agent: try container.decode(Agent.self, forKey: .agent))
        case "agent_removed":
            let target = try container.decode(String.self, forKey: .target)
            let reason = try container.decodeIfPresent(RemovalReason.self, forKey: .reason) ?? .unknown
            let to = try container.decodeIfPresent(String.self, forKey: .to)
            self = .agentRemoved(target: target, reason: reason, to: to)
        default:
            self = .unknown
        }
    }
}
