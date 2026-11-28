// Settings' Setup Check tab (DESIGN.md §4.5): parses the daemon's `doctor`
// response (§4.2) into rows, builds the row shown when the daemon cannot be
// reached, and builds the two rows the daemon can't produce itself
// (notification permission / Login Item status — both only readable from
// inside the running app). Judgement logic for the doctor checks stays
// entirely in the daemon ("doctor is the source of truth", §4.5) — this
// file only reshapes already-decided records into the row model the tab
// displays, plus decides the rows for the two app-only checks.
// UNUserNotificationCenter / SMAppService I/O stays in the app layer
// (SetupCheckView); this is pure logic so it's independently testable
// against fixture JSON strings.

import Foundation

/// ok / warn / fail, the three results the tab shows. The wire status
/// `info` (a check that was skipped and is no problem — §4.4) shows as
/// `.ok`. An unrecognized status string (e.g. a newer daemon's future
/// value) decodes to `.warn`
/// rather than failing to parse the whole row — a forward-compat default
/// that surfaces the anomaly without either hiding it (`.ok`) or overstating
/// it as a hard failure (`.fail`) sight unseen.
public enum SetupCheckStatus: String, Equatable, Sendable {
    case ok
    case warn
    case fail

    /// Maps a wire status string to a case, defaulting unrecognized values
    /// to `.warn` (see the type's doc comment). Not `init?(rawValue:)`
    /// (RawRepresentable's own failable initializer, still synthesized
    /// as-is) precisely because this one never fails.
    public static func from(wireValue: String) -> SetupCheckStatus {
        switch wireValue {
        case "ok", "info": return .ok
        case "fail": return .fail
        default: return .warn
        }
    }

    /// The ✓/⚠/✗ glyph the window shows at the start of each row (§4.5).
    public var symbol: String {
        switch self {
        case .ok: return "✓"
        case .warn: return "⚠"
        case .fail: return "✗"
        }
    }
}

/// One row of the Setup Check tab: a doctor check (from the daemon's
/// `doctor` response) or one of the two app-only checks (notification
/// permission / Login Item).
public struct SetupCheckRow: Equatable, Sendable, Identifiable {
    public let id: String
    public let status: SetupCheckStatus
    public let summary: String
    /// Secondary-text pointer to how to fix the problem, if there's
    /// something actionable to say (§4.5: "one remedy hint per row").
    public let hint: String?

    public init(id: String, status: SetupCheckStatus, summary: String, hint: String?) {
        self.id = id
        self.status = status
        self.summary = summary
        self.hint = hint
    }
}

/// The `doctor` response's wire shape (§4.2): `{"ok":true,"checks":[{"id",
/// "status","summary","hint"}]}`.
private struct DoctorCheckWire: Decodable {
    let id: String
    let status: String
    let summary: String
    let hint: String?
}

private struct DoctorChecksWire: Decodable {
    let checks: [DoctorCheckWire]
}

public enum SetupCheckParsing {
    /// Parses a `doctor` response line into rows. Malformed input (an empty
    /// or truncated line) yields a single fail row describing the parse
    /// failure rather than throwing or returning nothing — the window's job
    /// is exactly to surface "is the setup broken", and an unparseable
    /// doctor result is itself such a finding.
    public static func parseDoctorJSON(_ json: String) -> [SetupCheckRow] {
        guard let data = json.data(using: .utf8),
              let wire = try? JSONDecoder().decode(DoctorChecksWire.self, from: data)
        else {
            return [
                SetupCheckRow(
                    id: "doctor",
                    status: .fail,
                    summary: "Could not parse the daemon's doctor response",
                    hint: "run `shiibar-cc doctor` in a terminal to see the raw error"
                ),
            ]
        }
        return wire.checks.map { check in
            SetupCheckRow(
                id: check.id,
                status: SetupCheckStatus.from(wireValue: check.status),
                summary: check.summary,
                hint: check.hint
            )
        }
    }

    /// The Doctor box when the `doctor` request got no answer (the daemon
    /// cannot be reached, or the request failed): only the failed socket
    /// check (`daemon`) — the other checks run inside the daemon and cannot
    /// run without it (§4.5). The hint is not the CLI's "open Shiibar CC
    /// first": the app is already open, and it spawns and connects to the
    /// daemon itself, so restarting the app is what the user can do.
    public static func daemonUnreachableRows(socketPath: String, reason: String) -> [SetupCheckRow] {
        [
            SetupCheckRow(
                id: "daemon",
                status: .fail,
                summary: "daemon not reachable at \(socketPath): \(reason)",
                hint: "the daemon isn't responding; quit and reopen Shiibar CC"
            ),
        ]
    }
}

/// Notification authorization, reduced to the three states the row builder
/// cares about (mirrors `UNAuthorizationStatus`, without importing
/// UserNotifications into this Foundation-only module — the app layer maps
/// the real enum onto this one).
public enum NotificationPermissionState: Equatable, Sendable {
    case authorized
    case denied
    case notDetermined
}

/// Row builders for the two checks only the running app can answer (§4.5).
/// Judgement here is intentionally the mirror image of doctor's: these
/// aren't the daemon's business (a headless daemon process has no
/// notification authorization or Login Item registration of its own to
/// report on).
public enum SetupCheckAppSideRows {
    public static func notificationPermissionRow(state: NotificationPermissionState) -> SetupCheckRow {
        switch state {
        case .authorized:
            return SetupCheckRow(
                id: "notification_permission",
                status: .ok,
                summary: "Notification permission granted",
                hint: nil
            )
        case .denied:
            return SetupCheckRow(
                id: "notification_permission",
                status: .fail,
                summary: "Notification permission denied",
                hint: "System Settings > Notifications > Shiibar CC"
            )
        case .notDetermined:
            return SetupCheckRow(
                id: "notification_permission",
                status: .warn,
                summary: "Notification permission not yet requested",
                hint: "relaunch the app, or open System Settings > Notifications > Shiibar CC"
            )
        }
    }

    public static func loginItemRow(enabled: Bool) -> SetupCheckRow {
        if enabled {
            return SetupCheckRow(
                id: "login_item",
                status: .ok,
                summary: "Start at Login is enabled",
                hint: nil
            )
        }
        return SetupCheckRow(
            id: "login_item",
            status: .warn,
            summary: "Start at Login is disabled",
            hint: "enable it from the ⌄ menu > Settings > Start at Login"
        )
    }
}
