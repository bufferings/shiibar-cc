// Diagnostic log of the surfaces' key status (DESIGN.md §4.5 "Settings
// window", Troubleshooting > Key status log): the inputs that decide
// whether the selected row, the pin and the bottom panel's primary button
// use the accent color or gray (`UnifiedListState.isSurfaceKey`).
//
// Off by default. While the switch is ON, every line goes to the unified
// log at the default level (a field diagnostic must not sit at debug level,
// which `log stream` can drop — DESIGN.md §8), category `keystate`, all
// values public (no conversation content is ever logged here). A line that
// starts with `MISMATCH` names itself as the anomaly: the window's real key
// status and the state the colors follow disagree.

import AppKit
import os

private let keyStateLog = Logger(
    subsystem: Bundle.main.bundleIdentifier ?? "cc.shiibar.menubar",
    category: "keystate"
)

@MainActor
enum KeyStateDebugLog {
    /// UserDefaults key of the Settings switch (DESIGN.md §9).
    static let defaultsKey = "cc.shiibar.keyStateLog"

    /// The defaults the switch is read from: the store the Settings switch
    /// writes, handed over by `MainSurfaceController.start()`. Nil (never
    /// set, as in tests that do not start the controller) = OFF, so no
    /// test reads the machine's defaults.
    static var defaults: UserDefaults?

    /// Read on every call, so the switch applies the moment it flips.
    static var isEnabled: Bool { defaults?.bool(forKey: defaultsKey) ?? false }

    static func log(_ message: @autoclosure () -> String) {
        guard isEnabled else { return }
        let text = message()
        keyStateLog.notice("\(text, privacy: .public)")
    }

    /// `ClassName#address key=… visible=…`, or `nil`. The address tells two
    /// windows of the same class apart (the popover's window can be a new
    /// object on each show).
    static func describe(_ window: NSWindow?) -> String {
        guard let window else { return "nil" }
        let address = "\(Unmanaged.passUnretained(window).toOpaque())"
        return "\(type(of: window))#\(address) key=\(window.isKeyWindow) visible=\(window.isVisible)"
    }

    /// The app-wide part of every snapshot.
    static func appSnapshot() -> String {
        "appActive=\(NSApp.isActive) appKeyWindow=\(describe(NSApp.keyWindow))"
    }
}

/// Logs every window's key changes and the app's activation changes while
/// the switch is ON: these show whether AppKit made the surface key at all,
/// and in what order, independently of the surface's own observers.
@MainActor
final class KeyStateDebugObserver {
    private var observers: [NSObjectProtocol] = []
    private let center: NotificationCenter

    /// `onActivationChanged` runs after the app becomes or stops being
    /// active (the controller checks the colors' state against the windows).
    init(center: NotificationCenter = .default, onActivationChanged: @escaping @MainActor (String) -> Void) {
        self.center = center
        let windowEvents: [(Notification.Name, String)] = [
            (NSWindow.didBecomeKeyNotification, "didBecomeKey"),
            (NSWindow.didResignKeyNotification, "didResignKey"),
        ]
        for (name, label) in windowEvents {
            observers.append(center.addObserver(forName: name, object: nil, queue: nil) { notification in
                MainActor.assumeIsolated {
                    guard KeyStateDebugLog.isEnabled else { return }
                    let window = notification.object as? NSWindow
                    KeyStateDebugLog.log("window \(label): \(KeyStateDebugLog.describe(window)) \(KeyStateDebugLog.appSnapshot())")
                }
            })
        }
        let appEvents: [(Notification.Name, String)] = [
            (NSApplication.didBecomeActiveNotification, "didBecomeActive"),
            (NSApplication.didResignActiveNotification, "didResignActive"),
        ]
        for (name, label) in appEvents {
            observers.append(center.addObserver(forName: name, object: nil, queue: nil) { _ in
                MainActor.assumeIsolated {
                    guard KeyStateDebugLog.isEnabled else { return }
                    KeyStateDebugLog.log("app \(label): \(KeyStateDebugLog.appSnapshot())")
                    onActivationChanged("app \(label)")
                }
            })
        }
    }

    deinit {
        observers.forEach(center.removeObserver)
    }
}
