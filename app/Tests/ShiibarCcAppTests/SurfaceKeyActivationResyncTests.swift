import AppKit
import XCTest
@testable import ShiibarCcApp

/// DESIGN.md §4.5 "list surface colors": when the app becomes active or resigns
/// active, the visible surface's real key status is read again. AppKit can
/// post a window's `didBecomeKey` before the activation completes, with the
/// window not yet key, and then post no key notification when the
/// activation completes. The notifications come from a private center and
/// the window's key status is a stub, so no real window, popover or app
/// activation is involved.
@MainActor
final class SurfaceKeyActivationResyncTests: XCTestCase {
    private func makeModel() -> MainSurfaceModel {
        let defaults = InMemoryDefaults()
        defaults.startWithTheListOnly()
        return MainSurfaceModel(
            home: "/Users/example",
            defaults: defaults,
            textSize: TextSizeStore(defaults: defaults),
            requester: StubDaemonRequester(),
            resumeTerminal: { "apple-terminal" },
            schedule: { _, _ in },
            markReadSchedule: { _, _ in }
        )
    }

    private func post(_ name: Notification.Name, to center: NotificationCenter) {
        center.post(name: name, object: nil)
    }

    /// The popover's key notification was posted while it was not yet key
    /// and none followed: the activation sets the accent colors back.
    func testBecomeActiveRestoresTheKeyStatusAMissedKeyNotificationLeftStale() {
        let center = NotificationCenter()
        let model = makeModel()
        var popoverKey = false
        let resync = SurfaceKeyActivationResync(center: center, model: model, isKeyWindow: { surface in
            surface == .popover ? popoverKey : nil
        })
        model.surfaceDidShow(.popover)
        model.surfaceKeyChanged(surface: .popover, isKey: popoverKey)
        XCTAssertFalse(model.list.isSurfaceKey, "didBecomeKey posted with the window not yet key")
        popoverKey = true
        post(NSApplication.didBecomeActiveNotification, to: center)
        XCTAssertTrue(model.list.isSurfaceKey, "the activation reads the window's real key status")
        withExtendedLifetime(resync) {}
    }

    func testResignActiveReadsTheRealKeyStatusToo() {
        let center = NotificationCenter()
        let model = makeModel()
        var windowKey = true
        let resync = SurfaceKeyActivationResync(center: center, model: model, isKeyWindow: { surface in
            surface == .window ? windowKey : nil
        })
        model.surfaceDidShow(.window)
        model.surfaceKeyChanged(surface: .window, isKey: true)
        windowKey = false
        post(NSApplication.didResignActiveNotification, to: center)
        XCTAssertFalse(model.list.isSurfaceKey, "a missed didResignKey is corrected by the deactivation")
        windowKey = true
        post(NSApplication.didBecomeActiveNotification, to: center)
        XCTAssertTrue(model.list.isSurfaceKey)
        withExtendedLifetime(resync) {}
    }

    /// The report follows the surface on screen: the other surface's window
    /// is never asked.
    func testOnlyTheVisibleSurfaceIsRead() {
        let center = NotificationCenter()
        let model = makeModel()
        var asked: [MainSurface] = []
        let resync = SurfaceKeyActivationResync(center: center, model: model, isKeyWindow: { surface in
            asked.append(surface)
            return true
        })
        post(NSApplication.didBecomeActiveNotification, to: center)
        XCTAssertEqual(asked, [], "no surface on screen: nothing is read")
        model.surfaceDidShow(.popover)
        post(NSApplication.didBecomeActiveNotification, to: center)
        XCTAssertEqual(asked, [.popover])
        withExtendedLifetime(resync) {}
    }

    /// A surface whose window is gone (nil) leaves the key status as it is.
    func testNoWindowLeavesTheKeyStatusAlone() {
        let center = NotificationCenter()
        let model = makeModel()
        let resync = SurfaceKeyActivationResync(center: center, model: model, isKeyWindow: { _ in nil })
        model.surfaceDidShow(.popover)
        model.surfaceKeyChanged(surface: .popover, isKey: false)
        post(NSApplication.didBecomeActiveNotification, to: center)
        XCTAssertFalse(model.list.isSurfaceKey)
        withExtendedLifetime(resync) {}
    }

    func testOtherNotificationsDoNotResync() {
        let center = NotificationCenter()
        let model = makeModel()
        var asked = 0
        let resync = SurfaceKeyActivationResync(center: center, model: model, isKeyWindow: { _ in
            asked += 1
            return true
        })
        model.surfaceDidShow(.popover)
        post(NSApplication.willBecomeActiveNotification, to: center)
        post(NSApplication.willResignActiveNotification, to: center)
        post(NSWindow.didBecomeKeyNotification, to: center)
        XCTAssertEqual(asked, 0)
        withExtendedLifetime(resync) {}
    }

    func testReleasedResyncStopsObserving() {
        let center = NotificationCenter()
        let model = makeModel()
        var asked = 0
        var resync: SurfaceKeyActivationResync? = SurfaceKeyActivationResync(
            center: center, model: model, isKeyWindow: { _ in
                asked += 1
                return true
            })
        XCTAssertNotNil(resync)
        resync = nil
        model.surfaceDidShow(.popover)
        post(NSApplication.didBecomeActiveNotification, to: center)
        XCTAssertEqual(asked, 0)
    }

    /// Close Window's enabled state is sampled on the app's activation
    /// changes too: a window can become key with the activation alone.
    func testAppMenuModelSamplesOnActivationChanges() {
        let center = NotificationCenter()
        var keyWindow = false
        let menu = AppMenuModel(keyWindowProvider: { keyWindow }, center: center)
        keyWindow = true
        post(NSApplication.didBecomeActiveNotification, to: center)
        pump(until: { menu.hasClosableWindow })
        XCTAssertTrue(menu.hasClosableWindow)
        keyWindow = false
        post(NSApplication.didResignActiveNotification, to: center)
        pump(until: { !menu.hasClosableWindow })
        XCTAssertFalse(menu.hasClosableWindow)
    }

    private func pump(until condition: () -> Bool, timeout: TimeInterval = 3) {
        let deadline = Date().addingTimeInterval(timeout)
        while Date() < deadline, !condition() {
            RunLoop.main.run(until: Date().addingTimeInterval(0.02))
        }
    }
}
