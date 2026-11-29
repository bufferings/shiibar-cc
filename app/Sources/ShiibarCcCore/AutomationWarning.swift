// The Automation (TCC) warning row of the fixed footer (DESIGN.md §4.5
// "making failures visible"). Two causes share the one row, with the same
// text:
//  - the daemon's reconcile status lists a denied terminal: shown while the
//    latest status (snapshot, `reconcile_status`, Refresh's response) has a
//    non-empty `permission_denied`, gone once one arrives empty;
//  - a focus, Resume or Branch the app requested was denied the Automation
//    permission: shown from then on until the app quits.

import Foundation

public struct AutomationWarningState: Equatable, Sendable {
    /// The latest reconcile status lists a denied terminal.
    public private(set) var reconcileDenied = false
    /// A focus, Resume or Branch was denied the Automation permission.
    public private(set) var verbDenied = false

    public init() {}

    /// Whether the warning row shows.
    public var isShown: Bool { reconcileDenied || verbDenied }

    /// The latest reconcile status. nil (no round has completed yet) is no
    /// denial.
    public mutating func observeReconcile(_ status: ReconcileStatus?) {
        reconcileDenied = !(status?.permissionDenied.isEmpty ?? true)
    }

    /// A focus, Resume or Branch was denied the Automation permission.
    public mutating func noteVerbPermissionDenied() {
        verbDenied = true
    }
}
