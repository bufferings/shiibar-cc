import AppKit
import ShiibarCcCore
import SwiftUI
import XCTest
@testable import ShiibarCcApp

/// The key target across a switch of the window's pane layout (DESIGN.md
/// §4.5 "pane layout", "key operations"), the header row's geometry, and
/// Tab / Shift-Tab from the conversation pane: the main surface view is
/// hosted in a window the way the app hosts it, and the layout is switched
/// with the header row's icons. The window is
/// ordered in at an offscreen position without activating the app or
/// becoming key: a focus request reaches the search field only in a
/// visible window, so a hidden window would not show a focus move. Every
/// outward action is a spy — no daemon request, state dir, or
/// `UserDefaults.standard`.
@MainActor
final class LayoutSwitchFocusTests: XCTestCase {
    /// Keeps the frame given to it: AppKit would move a window placed
    /// outside every screen back onto one.
    private final class OffscreenWindow: NSWindow {
        override func constrainFrameRect(_ frameRect: NSRect, to screen: NSScreen?) -> NSRect { frameRect }
    }

    private var defaults = InMemoryDefaults()
    private var window: NSWindow?
    private var focusObservation: NSKeyValueObservation?
    private var requester = StubDaemonRequester()
    private var searches: [StubDaemonRequester.Sent] { requester.searches }
    private var shows: [StubDaemonRequester.Sent] { requester.shows }

    private let height: CGFloat = 640
    private var narrowWidth: CGFloat { CGFloat(MainWindowMetrics.initialWidth) }
    private var wideWidth: CGFloat { CGFloat(MainWindowMetrics.rightLayoutMinimumWidth) + 200 }

    override func setUp() {
        super.setUp()
        _ = NSApplication.shared
        defaults = InMemoryDefaults()
        requester = StubDaemonRequester()
    }

    override func tearDown() {
        focusObservation = nil
        window?.orderOut(nil)
        window = nil
        super.tearDown()
    }

    // MARK: - Harness

    /// Runs the main run loop (SwiftUI updates and the main-queue blocks
    /// they schedule) until `condition` holds, then once more, so a block
    /// queued by the last update has run too.
    private func pump(until condition: () -> Bool = { true }, timeout: TimeInterval = 3) {
        let deadline = Date().addingTimeInterval(timeout)
        while Date() < deadline, !condition() {
            RunLoop.main.run(until: Date().addingTimeInterval(0.02))
        }
        RunLoop.main.run(until: Date().addingTimeInterval(0.1))
    }

    private func makeModel() -> MainSurfaceModel {
        MainSurfaceModel(
            home: "/Users/example",
            defaults: defaults,
            textSize: TextSizeStore(defaults: defaults),
            requester: requester,
            schedule: { _, _ in },
            markReadSchedule: { _, _ in }
        )
    }

    /// The window as `MainSurfaceController.openWindow` sets it up: the
    /// same content view, the window shown, the initial focus request (the
    /// search field), and the conversations delivered (one by default).
    /// `layout` and `paneSize` are the saved layout and bottom pane step.
    private func openWindow(
        width: CGFloat, layout: PaneLayout = .bottom, paneSize: PaneSize = .minimized, conversations: [String] = ["s1"]
    ) throws -> (MainSurfaceModel, NSWindow) {
        defaults.set(layout.rawValue, forKey: MainSurfaceDefaultsKeys.paneLayout)
        defaults.set(paneSize.rawValue, forKey: MainSurfaceDefaultsKeys.bottomPaneSize)
        let model = makeModel()
        let window = OffscreenWindow(
            contentRect: NSRect(x: -40000, y: -40000, width: width, height: height),
            styleMask: [.titled, .closable, .miniaturizable, .resizable, .fullSizeContentView],
            backing: .buffered, defer: true)
        let hosting = FirstMouseHostingView(rootView: MainSurfaceView(model: model, textSize: model.textSize, surface: .window))
        return try show(hosting, in: window, surface: .window, model: model, conversations: conversations)
    }

    /// The popover's content (always the bottom layout), hosted in a plain
    /// borderless offscreen window as the popover hosts it.
    private func openPopoverContent(conversations: [String] = ["s1"]) throws -> (MainSurfaceModel, NSWindow) {
        let model = makeModel()
        let window = OffscreenWindow(
            contentRect: NSRect(x: -40000, y: -40000, width: CGFloat(TextSize.default.popoverWidth), height: height),
            styleMask: [.borderless], backing: .buffered, defer: true)
        let hosting = NSHostingView(rootView: MainSurfaceView(model: model, textSize: model.textSize, surface: .popover))
        return try show(hosting, in: window, surface: .popover, model: model, conversations: conversations)
    }

    private func show(
        _ hosting: NSHostingView<MainSurfaceView>, in window: NSWindow, surface: MainSurface, model: MainSurfaceModel,
        conversations: [String]
    ) throws -> (MainSurfaceModel, NSWindow) {
        // ARC holds the reference (release-on-close double-frees under XCTest).
        window.isReleasedWhenClosed = false
        hosting.sizingOptions = []
        hosting.safeAreaRegions = []
        window.contentView = hosting
        window.setFrameOrigin(NSPoint(x: -40000, y: -40000))
        self.window = window
        observeFocus(of: window, surface: surface, model: model)
        model.surfaceDidShow(surface)
        window.orderFrontRegardless()
        model.requestInitialFocus()
        pump(until: { MainSurfaceController.isSearchFieldFocused(in: window) })
        XCTAssertLessThan(window.frame.maxX, -30000, "the window must stay offscreen")
        XCTAssertTrue(MainSurfaceController.isSearchFieldFocused(in: window), "the surface opens with the search field focused")
        try XCTUnwrap(requester.openIndexes.last).finish(succeeded: true)
        let json = conversations.enumerated().map { index, id in
            #"{"session_id":"\#(id)","cwd":"/Users/example/demo","title":"t","updated_at":\#(100 - index),"live":false,"last_prompt":null}"#
        }
        try XCTUnwrap(searches.last).reply(#"{"ok":true,"conversations":[\#(json.joined(separator: ","))]}"#)
        pump()
        return (model, window)
    }

    /// Reports the search field's focus to the model on every first
    /// responder change, settled a tick later, as `MainSurfaceController`
    /// does (§4.5 "key operations").
    private func observeFocus(of window: NSWindow, surface: MainSurface, model: MainSurfaceModel) {
        focusObservation = window.observe(\.firstResponder) { window, _ in
            DispatchQueue.main.async {
                MainActor.assumeIsolated {
                    model.searchFieldFocusChanged(
                        surface: surface, focused: MainSurfaceController.isSearchFieldFocused(in: window))
                }
            }
        }
    }

    /// A click on one of the header row's layout icons.
    private func switchLayout(_ model: MainSurfaceModel, to layout: PaneLayout) {
        model.layoutClicked(layout)
        pump(until: { model.list.layout == layout })
        XCTAssertEqual(model.list.layout, layout)
    }

    /// The list has focus: the window itself is the first responder
    /// (`MainSurfaceController.focusList`), with a row selected.
    private func focusListWithSelectedRow(_ model: MainSurfaceModel, in window: NSWindow) {
        window.makeFirstResponder(nil)
        model.rowClicked(.conversation(sessionID: "s1"))
        pump()
        XCTAssertNotNil(model.list.selection)
        XCTAssertTrue(window.firstResponder === window)
    }

    private func searchField(in window: NSWindow) throws -> SearchTextField {
        try XCTUnwrap(Self.find(SearchTextField.self, in: try XCTUnwrap(window.contentView)))
    }

    private static func find<T: NSView>(_ type: T.Type, in view: NSView) -> T? {
        if let match = view as? T { return match }
        for subview in view.subviews {
            if let match = find(type, in: subview) { return match }
        }
        return nil
    }

    /// The conversation pane has focus: its web view, in this window, is
    /// the first responder.
    private func focusPane(_ model: MainSurfaceModel, in window: NSWindow) {
        let webView = model.webPane.webView
        pump(until: { webView.window === window })
        XCTAssertTrue(webView.window === window, "the pane's web view is in the window")
        window.makeFirstResponder(webView)
        pump()
        XCTAssertTrue(MainSurfaceController.responder(window.firstResponder, isInside: webView))
    }

    // MARK: - List focus

    func testListFocusStaysOnTheListAcrossLayoutSwitches() throws {
        for paneSize in [PaneSize.minimized, .normal] {
            let (model, window) = try openWindow(width: wideWidth, paneSize: paneSize)
            XCTAssertEqual(model.list.layout, .bottom)
            let field = try searchField(in: window)
            focusListWithSelectedRow(model, in: window)

            switchLayout(model, to: .right)
            XCTAssertTrue(window.firstResponder === window, "\(paneSize): the list keeps focus in the right layout")
            XCTAssertNotNil(model.list.selection)

            switchLayout(model, to: .bottom)
            XCTAssertTrue(window.firstResponder === window, "\(paneSize): the list keeps focus back at the bottom")
            XCTAssertNotNil(model.list.selection)
            XCTAssertTrue(try searchField(in: window) === field, "the search field is the same view in both layouts")
            window.orderOut(nil)
        }
    }

    // MARK: - Sections and the row drag keep the search field

    /// A drag of a row onto `hit` and its drop, with the pumps between.
    private func dragAndDrop(_ model: MainSurfaceModel, surface: MainSurface, row: String, onto hit: ListPointerHit) {
        model.pointerDown(surface: surface, surfaceWasKey: true, clickCount: 1)
        model.rowPressed(.conversation(sessionID: row), clickCount: 1, onStar: false, x: 10, y: 10)
        model.rowPressDragged(x: 10, y: 20)
        pump()
        XCTAssertNotNil(model.list.cardDrag, "\(surface)")
        model.cardDragMoved(hit)
        pump()
        model.cardDragEnded()
        pump()
    }

    private func clickHeading(_ model: MainSurfaceModel, surface: MainSurface, _ heading: ListHeading) {
        model.pointerDown(surface: surface, surfaceWasKey: true, clickCount: 1)
        model.headingClicked(heading)
        pump()
    }

    /// §4.5 "collapsing sections" / "row drag": adding the Starred section,
    /// closing and opening headings, and drops that move rows keep the same
    /// search field. A search field built anew would run the surface's
    /// earlier focus request again and take the focus (DESIGN.md §8.59).
    func testSectionChangesAndDropsKeepTheSearchField() throws {
        for surface in [MainSurface.window, .popover] {
            let conversations = ["s1", "s2", "s3"]
            let (model, window) = surface == .window
                ? try openWindow(width: narrowWidth, conversations: conversations)
                : try openPopoverContent(conversations: conversations)
            let field = try searchField(in: window)
            window.makeFirstResponder(nil)
            pump()

            model.starClicked(sessionID: "s1")
            model.starClicked(sessionID: "s2")
            pump()
            XCTAssertEqual(model.list.headings.map(\.heading), [.history, .starred, .recent], "\(surface)")
            clickHeading(model, surface: surface, .starred)
            XCTAssertEqual(model.list.headings.map(\.isOpen), [true, false, true], "\(surface)")
            clickHeading(model, surface: surface, .history)
            clickHeading(model, surface: surface, .history)
            clickHeading(model, surface: surface, .starred)

            // A reorder inside Starred, then a Recent row starred at a place.
            dragAndDrop(model, surface: surface, row: "s2", onto: .element(.row(.conversation(sessionID: "s1")), upperHalf: true))
            XCTAssertEqual(model.list.starredRows.map(\.sessionID), ["s2", "s1"], "\(surface)")
            dragAndDrop(model, surface: surface, row: "s3", onto: .element(.row(.conversation(sessionID: "s2")), upperHalf: false))
            XCTAssertEqual(model.list.starredRows.map(\.sessionID), ["s2", "s3", "s1"], "\(surface)")
            XCTAssertEqual(model.list.headings.map(\.heading), [.history, .starred], "\(surface)")

            XCTAssertTrue(try searchField(in: window) === field, "\(surface): the search field is not built anew")
            XCTAssertFalse(MainSurfaceController.isSearchFieldFocused(in: window),
                           "\(surface): no earlier focus request runs again")
            window.orderOut(nil)
            defaults = InMemoryDefaults()
        }
    }

    /// §4.5 "collapsing sections": a heading click on a window that is not
    /// key asks it to become key without moving its first responder and
    /// without activating the app. (Whether it becomes key cannot be seen
    /// here: an app that is not active has no key window, and the test must
    /// not activate it.)
    func testMakingTheSurfaceKeyKeepsItsFirstResponder() throws {
        let (_, window) = try openWindow(width: narrowWidth)
        let other = OffscreenWindow(
            contentRect: NSRect(x: -42000, y: -42000, width: 200, height: 100),
            styleMask: [.titled], backing: .buffered, defer: true)
        other.isReleasedWhenClosed = false
        other.orderFrontRegardless()
        other.makeKey()
        pump()
        let responder = window.firstResponder
        let wasActive = NSApp.isActive
        XCTAssertTrue(window.canBecomeKey)
        XCTAssertTrue(MainSurfaceController.isSearchFieldFocused(in: window))
        MainSurfaceController.makeKeyKeepingFocus(window)
        pump()
        XCTAssertTrue(window.firstResponder === responder, "the focus stays where it was")
        XCTAssertEqual(NSApp.isActive, wasActive, "the app is not activated")
        other.orderOut(nil)
    }

    // MARK: - Search field focus

    func testSearchFieldFocusKeepsItsTextAndCaretAcrossLayoutSwitches() throws {
        let (model, window) = try openWindow(width: wideWidth)
        model.query = "abc"
        pump()
        let field = try searchField(in: window)
        XCTAssertEqual(field.stringValue, "abc")
        XCTAssertTrue(MainSurfaceController.isSearchFieldFocused(in: window))
        let caret = NSRange(location: 1, length: 0)
        try XCTUnwrap(field.currentEditor()).selectedRange = caret

        switchLayout(model, to: .right)
        XCTAssertTrue(MainSurfaceController.isSearchFieldFocused(in: window), "the search field keeps focus on the right")
        XCTAssertEqual(field.stringValue, "abc")
        XCTAssertEqual(field.currentEditor()?.selectedRange, caret)

        switchLayout(model, to: .bottom)
        XCTAssertTrue(MainSurfaceController.isSearchFieldFocused(in: window), "the search field keeps focus at the bottom")
        XCTAssertEqual(field.stringValue, "abc")
        XCTAssertEqual(field.currentEditor()?.selectedRange, caret)
        XCTAssertEqual(model.query, "abc")
    }

    private func frameInWindow(_ view: NSView) -> NSRect {
        view.convert(view.bounds, to: nil)
    }

    /// The Refresh button's frame: its icon view takes the button's size.
    private func refreshButtonFrame(in window: NSWindow) throws -> NSRect {
        frameInWindow(try XCTUnwrap(Self.find(RefreshIconNSView.self, in: try XCTUnwrap(window.contentView))))
    }

    /// The header row spans the window in both layouts: the same search
    /// field stays (with its focus) across a switch, and its frame does not
    /// move (the row's elements are the same in both layouts).
    func testHeaderSearchFieldIsKeptAcrossLayoutSwitches() throws {
        let (model, window) = try openWindow(width: wideWidth)
        let field = try searchField(in: window)
        let host = try XCTUnwrap(field.superview)
        let bottom = frameInWindow(host)
        XCTAssertGreaterThan(bottom.width, 0)

        switchLayout(model, to: .right)
        pump()
        XCTAssertTrue(try searchField(in: window) === field, "the header keeps its search field")
        XCTAssertTrue(MainSurfaceController.isSearchFieldFocused(in: window))
        XCTAssertEqual(frameInWindow(host).minX, bottom.minX, accuracy: 0.5, "the left edge stays")
        XCTAssertEqual(frameInWindow(host).width, bottom.width, accuracy: 0.5, "the width stays")

        switchLayout(model, to: .bottom)
        pump()
        XCTAssertTrue(try searchField(in: window) === field)
        XCTAssertTrue(MainSurfaceController.isSearchFieldFocused(in: window))
        XCTAssertEqual(frameInWindow(host).minX, bottom.minX, accuracy: 0.5)
    }

    /// Without the counter the field ends one gap left of the Refresh
    /// button, and the ⌄ button stays inside the window: in the right
    /// layout at its 520pt minimum and at 1200pt, and in the bottom layout
    /// at the window's 360pt minimum, at text sizes 9, 13 and 18 — except
    /// where the header takes two rows (the 360pt window at 18, covered by
    /// `testTwoRowsAtTheMinimumWidth`). The row stays centered on the
    /// traffic lights.
    func testFieldFillsUpToTheButtons() throws {
        let cases: [(PaneLayout, CGFloat)] = [
            (.right, CGFloat(MainWindowMetrics.rightLayoutMinimumWidth)),
            (.right, 1200),
            (.bottom, CGFloat(MainWindowMetrics.minimumWidth)),
        ]
        for (layout, width) in cases {
            let (model, window) = try openWindow(width: width, layout: layout)
            XCTAssertEqual(model.list.layout, layout)
            let host = try XCTUnwrap(try searchField(in: window).superview)
            let anchor = try XCTUnwrap(Self.find(MenuAnchorNSView.self, in: try XCTUnwrap(window.contentView)))
            for points in [9, 13, 18] {
                let twoRows = WindowHeaderRows.isTwoRows(
                    windowWidth: Double(width), textSize: TextSize(clamping: points), isFullScreen: false)
                XCTAssertEqual(twoRows, layout == .bottom && points == 18, "\(layout) \(width) at \(points)")
                if twoRows { continue }
                setTextSize(model, points)
                let name = "\(layout) \(width) at \(points)"
                let refresh = try refreshButtonFrame(in: window)
                XCTAssertEqual(frameInWindow(host).maxX, refresh.minX - SurfaceMetrics.headerSpacing, accuracy: 0.5,
                               "\(name): one gap before Refresh")
                XCTAssertGreaterThan(host.frame.width, 0, name)
                XCTAssertLessThanOrEqual(frameInWindow(anchor).maxX, width - SurfaceMetrics.headerSide + 0.5,
                                         "\(name): ⌄ inside the window")
                let button = SurfaceScale(ratio: CGFloat(points) / 13).headerButton
                XCTAssertEqual(anchor.frame.width, button, accuracy: 0.5, "\(name): the button follows the text size")
                // §4.5 "header row": the row is centered on the traffic
                // lights, 26pt below the window's top.
                let contentHeight = try XCTUnwrap(window.contentView).frame.height
                XCTAssertEqual(contentHeight - frameInWindow(host).midY, 26, accuracy: 0.5, name)
                XCTAssertEqual(contentHeight - frameInWindow(anchor).midY, 26, accuracy: 0.5,
                               "\(name): the buttons are centered on the field")
            }
            window.orderOut(nil)
        }
    }

    /// The window at its 360pt minimum and text size 18 (§4.5 "header
    /// row"): the buttons on the first row, right-aligned and centered on
    /// the traffic lights; the search field across the second row inside
    /// the header's side paddings. Back at 13 the header is one row again.
    /// The field is the same view throughout, keeps the focus, its text and
    /// its caret, and the switch neither sends a search nor changes the
    /// query.
    func testTwoRowsAtTheMinimumWidth() throws {
        let width = CGFloat(MainWindowMetrics.minimumWidth)
        let (model, window) = try openWindow(width: width, layout: .bottom)
        model.query = "abc"
        pump()
        let field = try searchField(in: window)
        XCTAssertTrue(MainSurfaceController.isSearchFieldFocused(in: window))
        let caret = NSRange(location: 1, length: 0)
        try XCTUnwrap(field.currentEditor()).selectedRange = caret
        let searchesBefore = searches.count
        let contentView = try XCTUnwrap(window.contentView)
        let host = try XCTUnwrap(field.superview)
        let anchor = try XCTUnwrap(Self.find(MenuAnchorNSView.self, in: contentView))
        let oneRowHost = frameInWindow(host)

        setTextSize(model, 18)
        let scale = SurfaceScale(ratio: 18.0 / 13.0)
        pump(until: { self.frameInWindow(host).width > oneRowHost.width })
        XCTAssertTrue(try searchField(in: window) === field, "the same search field")
        XCTAssertTrue(MainSurfaceController.isSearchFieldFocused(in: window), "the field keeps the focus")
        XCTAssertEqual(field.stringValue, "abc")
        XCTAssertEqual(field.currentEditor()?.selectedRange, caret, "the caret stays")
        XCTAssertEqual(model.query, "abc")

        let contentHeight = contentView.frame.height
        let refresh = try refreshButtonFrame(in: window)
        XCTAssertEqual(frameInWindow(anchor).maxX, width - SurfaceMetrics.headerSide, accuracy: 0.5,
                       "the buttons end at the side padding")
        XCTAssertEqual(contentHeight - refresh.midY, 26, accuracy: 0.5, "the buttons are on the traffic lights")
        XCTAssertEqual(contentHeight - frameInWindow(anchor).midY, 26, accuracy: 0.5)
        XCTAssertEqual(frameInWindow(host).minX, SurfaceMetrics.headerSide, accuracy: 0.5, "the field's left edge")
        XCTAssertEqual(frameInWindow(host).maxX, width - SurfaceMetrics.headerSide, accuracy: 0.5,
                       "the field spans the second row")
        XCTAssertEqual(frameInWindow(host).height, scale.searchFieldHeight, accuracy: 0.5)
        let fieldTop = contentHeight - frameInWindow(host).maxY
        XCTAssertEqual(fieldTop, scale.windowHeaderPadding + scale.headerRowHeight + scale.windowHeaderPadding,
                       accuracy: 0.5, "the second row is under the first")

        setTextSize(model, 13)
        pump(until: { abs(self.frameInWindow(host).width - oneRowHost.width) <= 0.5 })
        XCTAssertTrue(try searchField(in: window) === field)
        XCTAssertTrue(MainSurfaceController.isSearchFieldFocused(in: window))
        XCTAssertEqual(field.currentEditor()?.selectedRange, caret)
        XCTAssertEqual(frameInWindow(host).minX, oneRowHost.minX, accuracy: 0.5, "one row again")
        XCTAssertEqual(frameInWindow(host).width, oneRowHost.width, accuracy: 0.5)
        XCTAssertEqual(frameInWindow(host).width, CGFloat(WindowHeaderRows.searchFieldMinimumAtBase), accuracy: 0.5,
                       "the field at 13 in a 360pt window is the minimum the decision uses")
        XCTAssertEqual(searches.count, searchesBefore, "no search is sent")
    }

    /// Two rows while a search has matches: the search field spans the
    /// whole second row (the header row has no hit counter), and the ‹ ›
    /// control is in the conversation pane's match row, below the header.
    func testTwoRowsWhileMatchesShowKeepTheFieldAcrossTheSecondRow() throws {
        let width = CGFloat(MainWindowMetrics.minimumWidth)
        let (model, window) = try openWindow(width: width, layout: .bottom, paneSize: .normal)
        setTextSize(model, 18)
        let searchesBefore = searches.count
        model.searchFor("needle")
        pump(until: { self.searches.count > searchesBefore })
        try XCTUnwrap(searches.last).reply(
            #"{"ok":true,"conversations":[{"session_id":"s1","cwd":"/Users/example/demo","title":"t","updated_at":100,"live":false,"last_prompt":null}]}"#)
        model.rowClicked(.conversation(sessionID: "s1"))
        pump(until: { !self.shows.isEmpty })
        try XCTUnwrap(shows.last).reply(StubReply.show(
            #"{"session_id":"s1","cwd":"/Users/example/demo","title":"t","messages":[{"seq":0,"role":"user","text":"a needle here"}]}"#))
        pump(until: { !model.hits.isEmpty })
        XCTAssertEqual(model.matchRow, .matches(current: 1, total: 1))

        let contentView = try XCTUnwrap(window.contentView)
        let host = try XCTUnwrap(try searchField(in: window).superview)
        let segmented = try XCTUnwrap(Self.find(NSSegmentedControl.self, in: contentView))
        let controlRect = { segmented.convert(segmented.alignmentRect(forFrame: segmented.bounds), to: nil) }
        pump(until: { abs(self.frameInWindow(host).maxX - (width - SurfaceMetrics.headerSide)) <= 0.5 })
        XCTAssertEqual(frameInWindow(host).minX, SurfaceMetrics.headerSide, accuracy: 0.5)
        XCTAssertEqual(frameInWindow(host).maxX, width - SurfaceMetrics.headerSide, accuracy: 0.5,
                       "the field spans the second row")
        XCTAssertGreaterThan(try refreshButtonFrame(in: window).minY, frameInWindow(host).maxY,
                             "the buttons are above the field")
        XCTAssertLessThan(controlRect().maxY, frameInWindow(host).minY, "‹ › is below the header, in the pane")
    }

    /// Widening the window at text size 18 joins the two rows at the
    /// threshold, with the same focused field.
    func testWideningTheWindowJoinsTheRows() throws {
        let (model, window) = try openWindow(width: CGFloat(MainWindowMetrics.minimumWidth), layout: .bottom)
        setTextSize(model, 18)
        let field = try searchField(in: window)
        let host = try XCTUnwrap(field.superview)
        XCTAssertTrue(MainSurfaceController.isSearchFieldFocused(in: window))
        let threshold = CGFloat(WindowHeaderRows.oneRowMinimumWidth(textSize: TextSize(clamping: 18), isFullScreen: false))
        window.setContentSize(NSSize(width: threshold, height: height))
        pump(until: { self.frameInWindow(host).minX > SurfaceMetrics.headerSide + 1 })
        XCTAssertTrue(try searchField(in: window) === field)
        XCTAssertTrue(MainSurfaceController.isSearchFieldFocused(in: window))
        let refresh = try refreshButtonFrame(in: window)
        XCTAssertEqual(frameInWindow(host).maxX, refresh.minX - SurfaceMetrics.headerSpacing, accuracy: 0.5,
                       "one row: one gap before Refresh")
        XCTAssertEqual(frameInWindow(host).width,
                       CGFloat(WindowHeaderRows.searchFieldMinimum(textSize: TextSize(clamping: 18))), accuracy: 0.5,
                       "the field at its minimum")
    }

    private func setTextSize(_ model: MainSurfaceModel, _ points: Int) {
        model.textSize.reset()
        for _ in 0..<abs(points - 13) {
            if points > 13 { model.textSize.increase() } else { model.textSize.decrease() }
        }
        pump()
        XCTAssertEqual(model.textSize.size.points, points)
    }

    /// §4.5 "bottom pane": a bottom pane lower than the title row and the
    /// match row leaves the match row out entirely (no ‹ ›, no clipped
    /// row); ⌘G still moves through the hits. A taller pane shows it.
    func testALowBottomPaneLeavesTheMatchRowOut() throws {
        for (fraction, showsRow) in [(0.01, false), (0.6, true)] {
            defaults.set(fraction, forKey: MainSurfaceDefaultsKeys.bottomPaneFraction)
            let (model, window) = try openWindow(width: 600, layout: .bottom, paneSize: .normal)
            let searchesBefore = searches.count
            model.searchFor("needle")
            pump(until: { self.searches.count > searchesBefore })
            try XCTUnwrap(searches.last).reply(
                #"{"ok":true,"conversations":[{"session_id":"s1","cwd":"/Users/example/demo","title":"t","updated_at":100,"live":false,"last_prompt":null}]}"#)
            model.rowClicked(.conversation(sessionID: "s1"))
            pump(until: { !self.shows.isEmpty })
            try XCTUnwrap(shows.last).reply(StubReply.show(
                #"{"session_id":"s1","cwd":"/Users/example/demo","title":"t","messages":[{"seq":0,"role":"user","text":"needle one"},{"seq":1,"role":"assistant","text":"needle two"}]}"#))
            pump(until: { model.hits.count == 2 })
            XCTAssertEqual(model.matchRow, .matches(current: 2, total: 2), "the state is the model's either way")
            let contentView = try XCTUnwrap(window.contentView)
            if showsRow {
                pump(until: { Self.find(NSSegmentedControl.self, in: contentView) != nil })
                XCTAssertNotNil(Self.find(NSSegmentedControl.self, in: contentView), "a tall pane shows the row")
            } else {
                pump()
                XCTAssertNil(Self.find(NSSegmentedControl.self, in: contentView), "a low pane leaves the row out")
                model.navigateToOlderHit()
                XCTAssertEqual(model.matchRow?.text, "Match 1 of 2", "‹ / ⇧⌘G still move")
            }
            window.orderOut(nil)
        }
    }

    /// The right layout while a search has matches: the field still ends
    /// one gap left of Refresh (the header row has no hit counter), the ⌄
    /// button stays inside the window, and the ‹ › control is in the
    /// conversation pane's match row below the header, at 520 and 1200pt
    /// and at text sizes 9, 13 and 18.
    func testFieldFillsUpToTheButtonsWhileMatchesShow() throws {
        for width in [CGFloat(MainWindowMetrics.rightLayoutMinimumWidth), 1200] {
            let (model, window) = try openWindow(width: width, layout: .right)
            XCTAssertEqual(model.list.layout, .right)
            let searchesBefore = searches.count
            model.searchFor("needle")
            pump(until: { self.searches.count > searchesBefore })
            try XCTUnwrap(searches.last).reply(
                #"{"ok":true,"conversations":[{"session_id":"s1","cwd":"/Users/example/demo","title":"t","updated_at":100,"live":false,"last_prompt":null}]}"#)
            model.rowClicked(.conversation(sessionID: "s1"))
            pump(until: { !self.shows.isEmpty })
            try XCTUnwrap(shows.last).reply(StubReply.show(
                #"{"session_id":"s1","cwd":"/Users/example/demo","title":"t","messages":[{"seq":0,"role":"user","text":"a needle here"},{"seq":1,"role":"assistant","text":"needle and needle"}]}"#))
            pump(until: { !model.hits.isEmpty })
            XCTAssertEqual(model.matchRow?.text, "Match 3 of 3")

            let contentView = try XCTUnwrap(window.contentView)
            let host = try XCTUnwrap(try searchField(in: window).superview)
            let anchor = try XCTUnwrap(Self.find(MenuAnchorNSView.self, in: contentView))
            for points in [9, 13, 18] {
                setTextSize(model, points)
                XCTAssertEqual(model.list.layout, .right, "\(points)")
                // A text size change re-lays out the header over several
                // run loop turns; wait for the row to settle.
                pump(until: {
                    guard let refresh = try? self.refreshButtonFrame(in: window) else { return false }
                    return abs(self.frameInWindow(host).maxX - (refresh.minX - SurfaceMetrics.headerSpacing)) <= 0.5
                })
                let segmented = try XCTUnwrap(Self.find(NSSegmentedControl.self, in: contentView))
                let control = segmented.convert(segmented.alignmentRect(forFrame: segmented.bounds), to: nil)
                XCTAssertEqual(frameInWindow(host).maxX,
                               try refreshButtonFrame(in: window).minX - SurfaceMetrics.headerSpacing, accuracy: 0.5,
                               "\(width) at \(points): one gap before Refresh")
                XCTAssertLessThanOrEqual(frameInWindow(anchor).maxX, width - SurfaceMetrics.headerSide + 0.5,
                                         "\(width) at \(points): ⌄ inside the window")
                XCTAssertLessThan(control.maxY, frameInWindow(host).minY,
                                  "\(width) at \(points): ‹ › is below the header, in the pane")
                XCTAssertGreaterThan(host.frame.width, 0, "\(width) at \(points)")
            }
            window.orderOut(nil)
        }
    }

    // MARK: - Conversation pane focus

    func testPaneFocusDoesNotMoveToTheSearchFieldAcrossLayoutSwitches() throws {
        let (model, window) = try openWindow(width: wideWidth, paneSize: .normal)
        focusListWithSelectedRow(model, in: window)
        focusPane(model, in: window)

        switchLayout(model, to: .right)
        XCTAssertFalse(MainSurfaceController.isSearchFieldFocused(in: window), "the search field does not take focus")
        switchLayout(model, to: .bottom)
        XCTAssertFalse(MainSurfaceController.isSearchFieldFocused(in: window), "the search field does not take focus")
    }

    // MARK: - Focus requests after a layout switch

    func testCommandFAfterALayoutSwitchFocusesTheSearchFieldWithTheCaretAtTheEnd() throws {
        // ⌘F (§4.5 "key operations"): the request reaches the field in the
        // new layout, with the caret at the end of the kept text.
        let (model, window) = try openWindow(width: wideWidth)
        model.query = "abc"
        focusListWithSelectedRow(model, in: window)
        switchLayout(model, to: .right)
        XCTAssertTrue(window.firstResponder === window)

        _ = model.handleKey(key: .other(charactersIgnoringModifiers: "f"), modifiers: [.command], surface: .window,
                            hasMarkedText: false, searchFieldFocused: false)
        pump(until: { MainSurfaceController.isSearchFieldFocused(in: window) })
        XCTAssertTrue(MainSurfaceController.isSearchFieldFocused(in: window))
        XCTAssertEqual(try searchField(in: window).currentEditor()?.selectedRange, NSRange(location: 3, length: 0))
    }

    func testThePopoversContentFocusesTheSearchFieldWhenItOpens() throws {
        // §4.5 "popover": opening focuses the search field.
        let (_, window) = try openPopoverContent()
        XCTAssertTrue(MainSurfaceController.isSearchFieldFocused(in: window))
    }

    // MARK: - Tab from the conversation pane (§4.5 "key operations")

    /// Whether a run of key view steps (the window's own Tab traversal),
    /// starting from the current first responder, focuses the search field.
    private func keyViewStepsReachTheSearchField(in window: NSWindow, count: Int, backward: Bool) -> Bool {
        var reached = false
        for _ in 0..<count {
            if backward {
                window.selectPreviousKeyView(nil)
            } else {
                window.selectNextKeyView(nil)
            }
            reached = reached || MainSurfaceController.isSearchFieldFocused(in: window)
        }
        return reached
    }

    /// The header row stays on screen in every layout and step (the
    /// maximized bottom pane included): the search field stays a Tab target
    /// from the pane.
    func testTabFromThePaneReachesTheSearchField() throws {
        let cases: [(PaneLayout, PaneSize)] = [(.right, .normal), (.bottom, .normal), (.bottom, .maximized)]
        for (layout, paneSize) in cases {
            let (model, window) = try openWindow(width: wideWidth, layout: layout, paneSize: paneSize)
            focusListWithSelectedRow(model, in: window)
            focusPane(model, in: window)
            XCTAssertTrue(keyViewStepsReachTheSearchField(in: window, count: 6, backward: false),
                          "\(layout) \(paneSize): Tab reaches the search field")
            focusPane(model, in: window)
            XCTAssertTrue(keyViewStepsReachTheSearchField(in: window, count: 6, backward: true),
                          "\(layout) \(paneSize): Shift-Tab reaches the search field")
            window.orderOut(nil)
        }
    }
}
