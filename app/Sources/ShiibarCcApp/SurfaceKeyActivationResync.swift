import AppKit

/// Re-reads the visible surface's real key status when the app becomes
/// active or resigns active (DESIGN.md §4.5 "list surface colors"). AppKit can
/// post the window's `didBecomeKey` before the activation it belongs to has
/// completed, while the window is not yet key, and post no further key
/// notification when the activation completes; a surface that followed the
/// key notifications alone would keep the inactive colors while it is key.
/// The notification center is injected so tests post the notifications
/// themselves.
@MainActor
final class SurfaceKeyActivationResync {
    private let center: NotificationCenter
    private var observers: [NSObjectProtocol] = []

    /// `isKeyWindow`: the surface's window's real key status; nil when the
    /// surface has no window on screen.
    init(
        center: NotificationCenter,
        model: MainSurfaceModel,
        isKeyWindow: @escaping @MainActor (MainSurface) -> Bool?
    ) {
        self.center = center
        let names: [Notification.Name] = [
            NSApplication.didBecomeActiveNotification,
            NSApplication.didResignActiveNotification,
        ]
        // No queue: AppKit posts the activation notifications on the main
        // thread.
        observers = names.map { name in
            center.addObserver(forName: name, object: nil, queue: nil) { [weak model] _ in
                MainActor.assumeIsolated {
                    guard let model else { return }
                    Self.resync(model: model, isKeyWindow: isKeyWindow)
                }
            }
        }
    }

    deinit {
        observers.forEach(center.removeObserver)
    }

    /// Reports the visible surface's real key status to the model (which
    /// ignores a report that changes nothing).
    static func resync(model: MainSurfaceModel, isKeyWindow: @MainActor (MainSurface) -> Bool?) {
        guard let surface = model.visibleSurface, let isKey = isKeyWindow(surface) else { return }
        model.surfaceKeyChanged(surface: surface, isKey: isKey)
    }
}
