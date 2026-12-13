import XCTest

@testable import ShiibarCcCore

/// The shared list state machine (DESIGN.md §4.5 "row selection" / "row
/// click" / "row double-click" / "pane layout" / "bottom pane" / "key
/// operations", §4.6 "display state rules" / "History refetch
/// triggers" / "bottom panel").
final class UnifiedListStateTests: XCTestCase {
    /// Running: t1 (s1, newest), t2 (s2). History: h1, h2, h3.
    private func populated(columns: PaneSetup = .listOnly) -> UnifiedListState {
        var state = UnifiedListState(home: UL.home, now: UL.now)
        state.apply(columns)
        state.handle(.agentsUpdated([
            UL.agent("t1", session: "s1", createdAt: 20),
            UL.agent("t2", session: "s2", createdAt: 10),
        ]))
        state.handle(.historyDelivered(
            [UL.summary("s1", live: true), UL.summary("h1"), UL.summary("h2"), UL.summary("h3")],
            isFiltered: false))
        return state
    }

    private var order: [UnifiedRowKey] {
        [.running(target: "t1"), .running(target: "t2"),
         .conversation(sessionID: "h1"), .conversation(sessionID: "h2"), .conversation(sessionID: "h3")]
    }

    // MARK: - Launch and ↑ / ↓

    func testLaunchHasNoSelection() {
        let state = populated()
        XCTAssertNil(state.selection)
        XCTAssertEqual(state.visibleRows.map(\.id), order)
        XCTAssertEqual(state.paneContent, .hidden)
        XCTAssertEqual(populated(columns: .right).paneContent, .noSelection)
    }

    func testArrowWithoutSelectionSelectsTheFirstRow() {
        for event in [UnifiedListEvent.moveUp, .moveDown] {
            var state = populated()
            let effects = state.handle(event)
            XCTAssertEqual(state.selection?.key, .running(target: "t1"), "\(event)")
            XCTAssertEqual(effects, [.scrollSelectionIntoView], "\(event): minimized pane, no load")
        }
    }

    func testArrowWithNoRowsDoesNothing() {
        var state = UnifiedListState(home: UL.home, now: UL.now)
        XCTAssertEqual(state.handle(.moveDown), [])
        XCTAssertNil(state.selection)
    }

    func testArrowsMoveAndStopAtTheEdges() {
        var state = populated()
        state.handle(.moveDown) // t1
        XCTAssertEqual(state.handle(.moveUp), [], "top edge: no move")
        XCTAssertEqual(state.selection?.key, .running(target: "t1"))
        for expected in order.dropFirst() {
            XCTAssertEqual(state.handle(.moveDown), [.scrollSelectionIntoView])
            XCTAssertEqual(state.selection?.key, expected)
        }
        XCTAssertEqual(state.handle(.moveDown), [], "bottom edge: no move")
        XCTAssertEqual(state.selection?.key, .conversation(sessionID: "h3"))
        state.handle(.moveUp)
        XCTAssertEqual(state.selection?.key, .conversation(sessionID: "h2"))
    }

    func testArrowsMoveWithinSearchResultsOnly() {
        var state = populated()
        state.handle(.historyDelivered([UL.summary("s2"), UL.summary("h2")], isFiltered: true))
        XCTAssertEqual(state.visibleRows.map(\.id), [.running(target: "t2"), .conversation(sessionID: "h2")])
        state.handle(.moveDown)
        state.handle(.moveDown)
        XCTAssertEqual(state.selection?.key, .conversation(sessionID: "h2"))
        state.handle(.moveDown)
        XCTAssertEqual(state.selection?.key, .conversation(sessionID: "h2"))
    }

    /// ⌘↑ / ⌘↓ step the bottom pane one step
    /// (§4.5 "bottom pane"): minimized ↔ normal ↔ maximized, nothing past
    /// the ends. Opening the pane loads the selected conversation;
    /// minimizing moves the focus to the list; leaving maximized brings the
    /// selection back into view.
    func testPaneStepsInTheBottomLayout() {
        var state = populated()
        state.handle(.rowClicked(.conversation(sessionID: "h1")))
        XCTAssertEqual(state.paneSize, .minimized)
        XCTAssertEqual(state.handle(.paneStepDown), [], "minimized: nothing below")
        XCTAssertEqual(state.handle(.paneStepUp),
                       [.persistPaneSize(.normal), .loadConversation(sessionID: "h1")])
        XCTAssertTrue(state.isListVisible)
        XCTAssertTrue(state.isConversationPaneVisible)
        XCTAssertEqual(state.handle(.paneStepUp), [.persistPaneSize(.maximized)])
        XCTAssertFalse(state.isListVisible, "maximized: the list is covered")
        XCTAssertEqual(state.handle(.paneStepUp), [], "maximized: nothing above")
        XCTAssertEqual(state.handle(.paneStepDown), [.persistPaneSize(.normal), .scrollSelectionIntoView])
        XCTAssertEqual(state.handle(.paneStepDown), [.persistPaneSize(.minimized), .focusList])
        XCTAssertFalse(state.isConversationPaneVisible)
        XCTAssertEqual(state.paneContent, .hidden)
    }

    /// The title row's step control sets a step directly, skipping the
    /// normal step (§4.5 "bottom pane"): minimized -> maximized loads the
    /// selected conversation and covers the list; maximized -> minimized
    /// moves the focus to the list and brings the selection back into view.
    func testPaneStepSetDirectly() {
        var state = populated()
        state.handle(.rowClicked(.conversation(sessionID: "h1")))
        XCTAssertEqual(state.paneSize, .minimized)
        XCTAssertEqual(state.handle(.paneSizeChanged(.maximized)),
                       [.persistPaneSize(.maximized), .loadConversation(sessionID: "h1")])
        XCTAssertFalse(state.isListVisible)
        XCTAssertEqual(state.handle(.paneSizeChanged(.maximized)), [], "the current step: nothing")
        XCTAssertEqual(state.handle(.paneSizeChanged(.minimized)),
                       [.persistPaneSize(.minimized), .focusList, .scrollSelectionIntoView])
        XCTAssertTrue(state.isListVisible)
        XCTAssertFalse(state.isConversationPaneVisible)
    }

    /// Minimizing while the search field has focus keeps the focus there.
    func testMinimizingKeepsTheSearchFieldFocus() {
        var state = populated(columns: .bottom)
        state.handle(.searchFieldFocusChanged(true))
        XCTAssertEqual(state.handle(.paneSizeChanged(.minimized)), [.persistPaneSize(.minimized)])
    }

    /// The right layout has no steps: ⌘↑ / ⌘↓ do nothing there.
    func testPaneStepsDoNothingInTheRightLayout() {
        var state = populated(columns: .right)
        state.handle(.rowClicked(.conversation(sessionID: "h1")))
        let size = state.paneSize
        XCTAssertEqual(state.handle(.paneStepUp), [])
        XCTAssertEqual(state.handle(.paneStepDown), [])
        XCTAssertEqual(state.paneSize, size)
        XCTAssertTrue(state.isListVisible)
        XCTAssertTrue(state.isConversationPaneVisible)
    }

    /// The decided commands reach the same events.
    func testPerformPaneSteps() {
        var state = populated(columns: .bottom)
        XCTAssertEqual(state.perform(.paneStepUp), [.persistPaneSize(.maximized)])
        XCTAssertEqual(state.perform(.paneStepDown), [.persistPaneSize(.normal)])
    }

    /// Without a selection the bottom pane shows its title row only; the
    /// right layout shows the no-selection text (§4.6).
    func testPaneContentPerLayoutAndStep() {
        XCTAssertEqual(populated(columns: .listOnly).paneContent, .hidden)
        XCTAssertEqual(populated(columns: .bottom).paneContent, .noSelection)
        XCTAssertEqual(populated(columns: .right).paneContent, .noSelection)
        XCTAssertNil(populated(columns: .right).listBottomPanel, "right: the panel is in the pane")
        XCTAssertNotNil(populated(columns: .bottom).listBottomPanel)
        XCTAssertNotNil(populated(columns: .listOnly).listBottomPanel)
    }

    /// §4.5 "row selection": the selection is active while the keys act on
    /// the list — the surface is key and the search field does not have
    /// focus (there ↑ / ↓ and Enter work on the search). Focus back on the
    /// list makes it active again.
    func testSelectionIsInactiveInTheSearchField() {
        var state = populated()
        state.handle(.moveDown)
        XCTAssertTrue(state.isSelectionActive)
        state.handle(.searchFieldFocusChanged(true))
        XCTAssertFalse(state.isSelectionActive)
        state.handle(.searchFieldFocusChanged(false))
        XCTAssertTrue(state.isSelectionActive)
    }

    func testSelectionLookFollowsFocusAndKeyStatus() {
        struct Case {
            let name: String
            let surfaceKey: Bool
            let searchFieldFocused: Bool
            let active: Bool
        }
        let cases = [
            Case(name: "key, list focus", surfaceKey: true, searchFieldFocused: false, active: true),
            Case(name: "key, search field focus", surfaceKey: true, searchFieldFocused: true, active: false),
            Case(name: "not key, list focus", surfaceKey: false, searchFieldFocused: false, active: false),
            Case(name: "not key, search field focus", surfaceKey: false, searchFieldFocused: true, active: false),
        ]
        for columns in [PaneSetup.listOnly, .right] {
            for testCase in cases {
                let name = "\(columns), \(testCase.name)"
                var state = populated(columns: columns)
                state.handle(.rowClicked(.conversation(sessionID: "h1")))
                XCTAssertEqual(state.handle(.surfaceKeyChanged(testCase.surfaceKey)), [], name)
                XCTAssertEqual(state.handle(.searchFieldFocusChanged(testCase.searchFieldFocused)), [], name)
                XCTAssertEqual(state.isSurfaceKey, testCase.surfaceKey, name)
                XCTAssertEqual(state.isSelectionActive, testCase.active, name)
                // The key hints and the bottom panel's buttons follow the
                // search field's focus, not the key status (§4.5 "key
                // hints", §4.6 "bottom panel").
                XCTAssertEqual(state.footerHints,
                               testCase.searchFieldFocused ? [.search, .history, .list] : [.move], name)
                let buttonsShown = !testCase.searchFieldFocused
                if columns == .listOnly {
                    XCTAssertEqual(state.listBottomPanel?.buttons != nil, buttonsShown, name)
                } else {
                    guard case .conversation(let pane) = state.paneContent else { return XCTFail("expected a pane") }
                    XCTAssertEqual(pane.bottomPanel.buttons != nil, buttonsShown, name)
                }
                // The key status changes no selection and no page.
                XCTAssertEqual(state.selection?.key, .conversation(sessionID: "h1"), name)
            }
        }
    }

    // MARK: - Click

    /// §4.5 "row click": a click on an unselected row only selects it and
    /// moves focus to the list; it never opens a minimized bottom pane. A
    /// visible pane shows the selected conversation (so it loads there).
    func testRowClickOnlySelects() {
        struct Case {
            let name: String
            let columns: PaneSetup
            /// Select this row first (nil = start with no selection).
            let preselected: UnifiedRowKey?
            let clicked: UnifiedRowKey
            let expectedSessionID: String
            let expectedEffects: [UnifiedListEffect]
        }
        let cases = [
            Case(name: "minimized, History, no selection", columns: .listOnly, preselected: nil,
                 clicked: .conversation(sessionID: "h2"), expectedSessionID: "h2", expectedEffects: [.focusList]),
            Case(name: "minimized, Running, no selection", columns: .listOnly, preselected: nil,
                 clicked: .running(target: "t2"), expectedSessionID: "s2", expectedEffects: [.focusList]),
            Case(name: "minimized, another row selected", columns: .listOnly, preselected: .conversation(sessionID: "h1"),
                 clicked: .conversation(sessionID: "h3"), expectedSessionID: "h3", expectedEffects: [.focusList]),
            Case(name: "right, History", columns: .right, preselected: nil,
                 clicked: .conversation(sessionID: "h2"), expectedSessionID: "h2",
                 expectedEffects: [.focusList, .loadConversation(sessionID: "h2")]),
            Case(name: "bottom, History", columns: .bottom, preselected: nil,
                 clicked: .conversation(sessionID: "h2"), expectedSessionID: "h2",
                 expectedEffects: [.focusList, .loadConversation(sessionID: "h2")]),
            Case(name: "right, another row selected", columns: .right, preselected: .conversation(sessionID: "h1"),
                 clicked: .running(target: "t1"), expectedSessionID: "s1",
                 expectedEffects: [.focusList, .loadConversation(sessionID: "s1")]),
        ]
        for testCase in cases {
            var state = populated(columns: testCase.columns)
            if let preselected = testCase.preselected {
                state.handle(.rowClicked(preselected))
            }
            let effects = state.handle(.rowClicked(testCase.clicked))
            XCTAssertEqual(state.selection, RowSelection(key: testCase.clicked, sessionID: testCase.expectedSessionID), testCase.name)
            XCTAssertEqual(effects, testCase.expectedEffects, testCase.name)
            if testCase.columns == .listOnly {
                XCTAssertEqual(state.paneContent, .hidden, testCase.name)
            }
        }
    }

    /// §4.5 "row click": a click on the selected row keeps it selected and
    /// moves focus to the list, whatever the look — active, the search
    /// field focused, or the surface not key at the press.
    func testClickOnTheSelectedRowKeepsIt() {
        let keys: [UnifiedRowKey] = [.conversation(sessionID: "h2"), .running(target: "t1")]
        let looks: [(name: String, surfaceKey: Bool, searchFieldFocused: Bool)] = [
            ("active", true, false), ("search field focus", true, true), ("not key", false, false),
        ]
        for columns in [PaneSetup.listOnly, .right] {
            for key in keys {
                for look in looks {
                    let name = "\(columns), \(key), \(look.name)"
                    var state = populated(columns: columns)
                    state.handle(.rowClicked(key))
                    let selection = state.selection
                    XCTAssertNotNil(selection, name)
                    state.handle(.surfaceKeyChanged(look.surfaceKey))
                    state.handle(.searchFieldFocusChanged(look.searchFieldFocused))
                    state.handle(.pointerDown(surfaceKey: look.surfaceKey, clickCount: 1, pressedAt: 1))
                    state.handle(.surfaceKeyChanged(true))
                    let effects = state.handle(.rowClicked(key))
                    XCTAssertEqual(state.selection, selection, "\(name): kept")
                    XCTAssertEqual(effects, [.focusList], name)
                    XCTAssertEqual(state.paneSize, columns.paneSize, "\(name): the pane keeps its step")
                    XCTAssertNil(state.selectionActiveAtPointerDown, "\(name): the snapshot is consumed")
                }
            }
        }
    }

    /// §4.5 "row selection": a click on the list's empty space deselects
    /// (a visible pane then shows `No conversation selected`), unless the
    /// surface was not key at the press — that click only makes it key.
    /// Without a press snapshot the current key status decides. With no
    /// selection it changes nothing.
    func testListBackgroundClickDeselects() {
        struct Case {
            let name: String
            /// The press snapshot (nil: no `.pointerDown`).
            let pressSurfaceKey: Bool?
            let surfaceKey: Bool
            let searchFieldFocused: Bool
            let expectDeselect: Bool
        }
        let cases = [
            Case(name: "key at the press", pressSurfaceKey: true, surfaceKey: true, searchFieldFocused: false,
                 expectDeselect: true),
            Case(name: "key, search field focus", pressSurfaceKey: true, surfaceKey: true, searchFieldFocused: true,
                 expectDeselect: true),
            Case(name: "not key at the press, key before the action", pressSurfaceKey: false, surfaceKey: true,
                 searchFieldFocused: false, expectDeselect: false),
            Case(name: "no press snapshot, key", pressSurfaceKey: nil, surfaceKey: true, searchFieldFocused: false,
                 expectDeselect: true),
            Case(name: "no press snapshot, not key", pressSurfaceKey: nil, surfaceKey: false,
                 searchFieldFocused: false, expectDeselect: false),
        ]
        for columns in [PaneSetup.listOnly, .right] {
            for testCase in cases {
                let name = "\(columns), \(testCase.name)"
                var state = populated(columns: columns)
                state.handle(.rowClicked(.conversation(sessionID: "h2")))
                state.handle(.searchFieldFocusChanged(testCase.searchFieldFocused))
                if let pressSurfaceKey = testCase.pressSurfaceKey {
                    state.handle(.pointerDown(surfaceKey: pressSurfaceKey))
                }
                state.handle(.surfaceKeyChanged(testCase.surfaceKey))
                XCTAssertEqual(state.handle(.listBackgroundClicked), [], name)
                XCTAssertNil(state.selectionActiveAtPointerDown, "\(name): the snapshot is consumed")
                if testCase.expectDeselect {
                    XCTAssertNil(state.selection, name)
                    XCTAssertEqual(state.paneContent, columns == .right ? .noSelection : .hidden, name)
                } else {
                    XCTAssertEqual(state.selection?.key, .conversation(sessionID: "h2"), name)
                }
            }
        }
        var none = populated()
        XCTAssertEqual(none.handle(.listBackgroundClicked), [])
        XCTAssertNil(none.selection, "no selection: nothing")
    }

    /// §4.5 "key operations": Esc with a selection deselects, in both
    /// layouts and every step; a visible pane then shows `No conversation
    /// selected` and keeps its step, a minimized pane stays minimized.
    func testEscapeDeselects() {
        for setup in PaneSetup.allCases {
            let name = "\(setup)"
            var state = populated(columns: setup)
            state.handle(.rowClicked(.conversation(sessionID: "h1")))
            XCTAssertEqual(state.perform(.deselect), [], name)
            XCTAssertNil(state.selection, name)
            XCTAssertEqual(state.paneContent, setup == .listOnly ? .hidden : .noSelection, name)
            XCTAssertEqual(state.paneSize, setup.paneSize, name)
        }
    }

    /// §4.5 "key operations", Esc in the search field with text: it clears
    /// the text only — the selection, the pane and the focus stay.
    func testEscapeWithSearchTextClearsOnlyTheText() {
        for setup in PaneSetup.allCases {
            var state = populated(columns: setup)
            state.handle(.rowClicked(.conversation(sessionID: "h1")))
            state.handle(.searchFieldFocusChanged(true))
            XCTAssertEqual(state.perform(.clearSearchText), [.clearSearchText], "\(setup)")
            XCTAssertEqual(state.selection?.key, .conversation(sessionID: "h1"), "\(setup)")
            XCTAssertEqual(state.paneSize, setup.paneSize, "\(setup)")
            XCTAssertTrue(state.isSearchFieldFocused, "\(setup)")
        }
    }

    /// A click on another row while the selection is inactive selects it as
    /// usual (click-through on a window that is not key — §4.5).
    func testClickOnAnotherRowWhileGraySelects() {
        for columns in [PaneSetup.listOnly, .right] {
            for selectFirst in [false, true] {
                let name = "\(columns), preselected: \(selectFirst)"
                var state = populated(columns: columns)
                if selectFirst { state.handle(.rowClicked(.conversation(sessionID: "h1"))) }
                state.handle(.surfaceKeyChanged(false))
                state.handle(.pointerDown(surfaceKey: false))
                state.handle(.surfaceKeyChanged(true))
                let effects = state.handle(.rowClicked(.conversation(sessionID: "h3")))
                XCTAssertEqual(state.selection, RowSelection(key: .conversation(sessionID: "h3"), sessionID: "h3"), name)
                XCTAssertEqual(effects, columns == .right ? [.focusList, .loadConversation(sessionID: "h3")] : [.focusList], name)
                XCTAssertTrue(state.isSelectionActive, "\(name): key again, the selection is active")
            }
        }
    }

    // MARK: - Double-click (§4.5 "row double-click")

    /// One mouse click as the app reports it: the press (with the system's
    /// click count and the live key status / focus), then the row's click
    /// action.
    @discardableResult
    private func click(
        _ state: inout UnifiedListState, _ key: UnifiedRowKey, count: Int = 1, pressedAt: TimeInterval? = nil,
        command: Bool = false
    ) -> [UnifiedListEffect] {
        state.handle(.pointerDown(surfaceKey: state.isSurfaceKey,
                                  clickCount: count, pressedAt: pressedAt, commandKey: command))
        return state.handle(.rowClicked(key))
    }

    /// How the clicked row looks at the first press.
    private enum RowLook: CaseIterable {
        case unselected
        case active
        /// Selected, with the search field focused: still active (§4.5
        /// "row selection").
        case activeSearchField
        case inactiveNotKey
    }

    private func prepared(_ look: RowLook, columns: PaneSetup, key: UnifiedRowKey) -> UnifiedListState {
        var state = populated(columns: columns)
        switch look {
        case .unselected:
            state.handle(.rowClicked(.conversation(sessionID: "h3")))
        case .active:
            state.handle(.rowClicked(key))
        case .activeSearchField:
            state.handle(.rowClicked(key))
            state.handle(.searchFieldFocusChanged(true))
        case .inactiveNotKey:
            state.handle(.rowClicked(key))
            state.handle(.surfaceKeyChanged(false))
        }
        return state
    }

    /// §4.5 "row click" / "row double-click": unselected / active / inactive ×
    /// click / double-click, minimized pane and right layout, Running (Jump)
    /// and History (Resume). A single click selects the row (a selected row
    /// stays selected); a double-click selects, focuses the list and runs
    /// the primary button whatever the row looked like. Neither deselects.
    func testClickAndDoubleClickByRowLook() {
        let rows: [(UnifiedRowKey, String, RowInvocation)] = [
            (.running(target: "t2"), "s2", .jump(target: "t2")),
            (.conversation(sessionID: "h1"), "h1", .resume(sessionID: "h1", cwd: "/Users/example/demo/web")),
        ]
        for columns in [PaneSetup.listOnly, .right] {
            for (key, sessionID, invocation) in rows {
                for look in RowLook.allCases {
                    let name = "\(columns), \(key), \(look)"
                    let load: [UnifiedListEffect] = columns == .right && look == .unselected
                        ? [.loadConversation(sessionID: sessionID)] : []

                    // Single click.
                    var single = prepared(look, columns: columns, key: key)
                    let clickEffects = click(&single, key, pressedAt: 50)
                    XCTAssertEqual(single.selection?.key, key, "\(name): the click keeps / makes the selection")
                    XCTAssertEqual(clickEffects, [.focusList] + load, name)

                    // Double-click.
                    var double = prepared(look, columns: columns, key: key)
                    let first = click(&double, key, count: 1, pressedAt: 50)
                    // AppKit: the click's focus effect makes the surface
                    // key and the list focused before the second press.
                    double.handle(.surfaceKeyChanged(true))
                    double.handle(.searchFieldFocusChanged(false))
                    let second = click(&double, key, count: 2, pressedAt: 50.2)
                    XCTAssertEqual(first.contains(.focusList), true, name)
                    XCTAssertEqual(second, [.focusList, .invoke(invocation)], name)
                    XCTAssertEqual(double.selection?.key, key, "\(name): a double-click never deselects")
                }
            }
        }
    }

    /// §4.5 "row double-click": with the primary button disabled, a
    /// double-click only selects and focuses the list.
    func testDoubleClickWithTheButtonDisabledOnlySelects() {
        var state = populated()
        state.handle(.historyDelivered([UL.summary("x", cwd: nil)], isFiltered: false))
        let key = UnifiedRowKey.conversation(sessionID: "x")
        click(&state, key)
        XCTAssertEqual(state.selectedRow?.primaryButton.isEnabled, false)
        XCTAssertEqual(click(&state, key, count: 2), [.focusList])
        XCTAssertEqual(state.selection?.key, key)
    }

    // MARK: - Rows the app cannot jump to (§4.5 "row double-click", "key operations")

    /// Running t1 (s1), t2 (s2) and `process:48213` (sp, a session in a
    /// terminal the app can't drive); History h1 and the live conversation
    /// `live` (no daemon entry for its session_id).
    private func withRowsThatCannotJump(columns: PaneSetup) -> UnifiedListState {
        var state = UnifiedListState(home: UL.home, now: UL.now)
        state.apply(columns)
        state.handle(.agentsUpdated([
            UL.agent("process:48213", session: "sp", createdAt: 30),
            UL.agent("t1", session: "s1", createdAt: 20),
            UL.agent("t2", session: "s2", createdAt: 10),
        ]))
        state.handle(.historyDelivered(
            [UL.summary("s1", live: true), UL.summary("h1"), UL.summary("live", live: true)],
            isFiltered: false))
        return state
    }

    /// Enter with list focus, the way the app runs it: decide from the
    /// state's key context, then perform.
    @discardableResult
    private func pressEnter(_ state: inout UnifiedListState, command: Bool = false) -> [UnifiedListEffect]? {
        let context = state.keyContext(isPopover: false, hasMarkedText: false)
        guard case .perform(let keyCommand) = UnifiedListKeys.decide(
            key: .returnKey, modifiers: command ? [.command] : [], context: context) else { return nil }
        return state.perform(keyCommand)
    }

    /// §4.5 "row double-click" / "key operations": on a row whose primary is
    /// the disabled Jump (the Running row of a session the app cannot jump
    /// to, and a live conversation left in History), Enter and a
    /// double-click show the conversation instead — focus moves to the
    /// conversation pane, and a minimized bottom pane opens to the normal
    /// step first — and never run Jump.
    func testEnterAndDoubleClickShowTheConversationOfARowThatCannotJump() {
        let rows: [(UnifiedRowKey, String, RowInvocation)] = [
            (.running(target: "process:48213"), "sp",
             .branch(sessionID: "sp", cwd: "/Users/example/demo/api")),
            (.conversation(sessionID: "live"), "live",
             .branch(sessionID: "live", cwd: "/Users/example/demo/web")),
        ]
        for columns in PaneSetup.allCases {
            for (key, sessionID, branch) in rows {
                let name = "\(columns), \(key)"
                let shown: [UnifiedListEffect] = columns == .listOnly
                    ? [.persistPaneSize(.normal), .focusConversationPane, .loadConversation(sessionID: sessionID)]
                    : [.focusConversationPane]

                // Enter.
                var enter = withRowsThatCannotJump(columns: columns)
                click(&enter, key)
                XCTAssertEqual(enter.selectedRow?.primaryButton, .undrivableJump, name)
                XCTAssertTrue(enter.selectedRowShowsConversation, name)
                XCTAssertEqual(pressEnter(&enter), shown, name)
                XCTAssertEqual(enter.paneSize, .normal, "\(name): a minimized pane opens")
                XCTAssertEqual(enter.selection?.key, key, name)

                // Double-click.
                var double = withRowsThatCannotJump(columns: columns)
                click(&double, key, count: 1, pressedAt: 50)
                double.handle(.surfaceKeyChanged(true))
                double.handle(.searchFieldFocusChanged(false))
                XCTAssertEqual(click(&double, key, count: 2, pressedAt: 50.2), [.focusList] + shown, name)
                XCTAssertEqual(double.paneSize, .normal, name)
                XCTAssertEqual(double.selection?.key, key, "\(name): a double-click never deselects")

                // A double-click on an unselected row selects it first.
                var fresh = withRowsThatCannotJump(columns: columns)
                click(&fresh, .conversation(sessionID: "h1"))
                click(&fresh, key, count: 1, pressedAt: 60)
                let second = click(&fresh, key, count: 2, pressedAt: 60.2)
                XCTAssertTrue(second.contains(.focusConversationPane), name)
                XCTAssertEqual(fresh.selection?.key, key, name)

                // ⌘Enter and ⌘ + double-click still run Branch.
                var commandEnter = withRowsThatCannotJump(columns: columns)
                click(&commandEnter, key)
                XCTAssertEqual(pressEnter(&commandEnter, command: true), [.invoke(branch)], name)
                var commandDouble = withRowsThatCannotJump(columns: columns)
                click(&commandDouble, key, count: 1)
                XCTAssertEqual(click(&commandDouble, key, count: 2, command: true), [.focusList, .invoke(branch)], name)
            }
        }
    }

    /// Rows with another primary button keep their Enter and double-click:
    /// an enabled Jump (iTerm2) jumps, and a disabled Resume (no cwd) only
    /// selects and focuses the list.
    func testOtherRowsKeepTheirEnterAndDoubleClick() {
        for columns in [PaneSetup.listOnly, .right] {
            var jump = withRowsThatCannotJump(columns: columns)
            click(&jump, .running(target: "t2"))
            XCTAssertFalse(jump.selectedRowShowsConversation)
            XCTAssertEqual(pressEnter(&jump), [.invoke(.jump(target: "t2"))], "\(columns)")

            var resume = withRowsThatCannotJump(columns: columns)
            resume.handle(.historyDelivered([UL.summary("x", cwd: nil)], isFiltered: false))
            let key = UnifiedRowKey.conversation(sessionID: "x")
            click(&resume, key)
            XCTAssertFalse(resume.selectedRowShowsConversation)
            XCTAssertNil(pressEnter(&resume), "\(columns): Enter on a disabled Resume is ignored")
            XCTAssertEqual(click(&resume, key, count: 2), [.focusList], "\(columns)")
        }
    }

    /// Assumption (§4.5 "row selection"): while the selected Running row
    /// that ended awaits the History refetch, every button is disabled and
    /// Enter does not show the conversation either.
    func testARowAwaitingTheRefetchDoesNotShowTheConversation() {
        var state = withRowsThatCannotJump(columns: .listOnly)
        click(&state, .running(target: "process:48213"))
        state.handle(.agentsUpdated([
            UL.agent("t1", session: "s1", createdAt: 20),
            UL.agent("t2", session: "s2", createdAt: 10),
        ]))
        XCTAssertTrue(state.isAwaitingRefetch)
        XCTAssertFalse(state.selectedRowShowsConversation)
        XCTAssertNil(pressEnter(&state))
        XCTAssertEqual(state.handle(.showConversation), [])
    }

    /// §4.5 "row double-click": ⌘ held at the second press runs Branch
    /// instead of Jump / Resume (like ⌘Enter with list focus); ⌘ is judged at
    /// the second press only. With Branch disabled the double-click only
    /// selects and focuses the list, and a single ⌘-click is a plain click.
    func testCommandDoubleClickRunsBranch() {
        struct Case {
            let name: String
            let key: UnifiedRowKey
            let firstCommand: Bool
            let secondCommand: Bool
            let expectedInvocation: RowInvocation?
        }
        let resumeH1 = RowInvocation.resume(sessionID: "h1", cwd: "/Users/example/demo/web")
        let branchH1 = RowInvocation.branch(sessionID: "h1", cwd: "/Users/example/demo/web")
        let branchS2 = RowInvocation.branch(sessionID: "s2", cwd: "/Users/example/demo/api")
        let cases = [
            Case(name: "History, ⌘ at both presses", key: .conversation(sessionID: "h1"),
                 firstCommand: true, secondCommand: true, expectedInvocation: branchH1),
            Case(name: "History, ⌘ at the second press only", key: .conversation(sessionID: "h1"),
                 firstCommand: false, secondCommand: true, expectedInvocation: branchH1),
            Case(name: "History, ⌘ at the first press only", key: .conversation(sessionID: "h1"),
                 firstCommand: true, secondCommand: false, expectedInvocation: resumeH1),
            Case(name: "Running, ⌘", key: .running(target: "t2"),
                 firstCommand: false, secondCommand: true, expectedInvocation: branchS2),
            Case(name: "Running without a session_id: Branch disabled", key: .running(target: "t0"),
                 firstCommand: false, secondCommand: true, expectedInvocation: nil),
            Case(name: "History without a cwd: Branch disabled", key: .conversation(sessionID: "x"),
                 firstCommand: false, secondCommand: true, expectedInvocation: nil),
        ]
        for columns in [PaneSetup.listOnly, .right] {
            for testCase in cases {
                let name = "\(columns), \(testCase.name)"
                var state = populated(columns: columns)
                state.handle(.agentsUpdated([
                    UL.agent("t0", status: .waiting, session: "", message: "Permission", createdAt: 5),
                    UL.agent("t1", session: "s1", createdAt: 20),
                    UL.agent("t2", session: "s2", createdAt: 10),
                ]))
                state.handle(.historyDelivered(
                    [UL.summary("h1"), UL.summary("h2"), UL.summary("x", cwd: nil)], isFiltered: false))
                let first = click(&state, testCase.key, count: 1, command: testCase.firstCommand)
                XCTAssertFalse(first.contains { if case .invoke = $0 { return true } else { return false } },
                               "\(name): a single ⌘-click runs nothing")
                let second = click(&state, testCase.key, count: 2, command: testCase.secondCommand)
                let invoked = second.compactMap { effect -> RowInvocation? in
                    if case .invoke(let invocation) = effect { return invocation } else { return nil }
                }
                XCTAssertEqual(invoked, testCase.expectedInvocation.map { [$0] } ?? [], name)
                XCTAssertTrue(second.contains(.focusList), name)
                XCTAssertEqual(state.selection?.key, testCase.key, "\(name): selected, never deselected")
                // Further clicks of the sequence never run anything again.
                XCTAssertEqual(click(&state, testCase.key, count: 3, command: true), [.focusList], name)
            }
        }
    }

    /// §4.5 "row click": a single click with ⌘ held is the same as a plain
    /// click (it selects; on the selected row it keeps the selection).
    func testCommandClickIsAPlainClick() {
        for columns in [PaneSetup.listOnly, .right] {
            var plain = populated(columns: columns)
            var command = populated(columns: columns)
            let key = UnifiedRowKey.conversation(sessionID: "h2")
            XCTAssertEqual(click(&command, key, command: true), click(&plain, key), "\(columns)")
            XCTAssertEqual(command.selection, plain.selection, "\(columns)")
            // A second, separate single click on the active selected row.
            XCTAssertEqual(click(&command, key, count: 1, command: true), click(&plain, key, count: 1), "\(columns)")
        }
    }

    /// §4.5 "row double-click": clicks 3+ of one sequence never run Jump /
    /// Resume again (nor deselect).
    func testTripleClickRunsTheActionOnce() {
        for columns in [PaneSetup.listOnly, .right] {
            var state = populated(columns: columns)
            let key = UnifiedRowKey.conversation(sessionID: "h2")
            click(&state, key, count: 1)
            XCTAssertEqual(click(&state, key, count: 2).filter { if case .invoke = $0 { return true } else { return false } },
                           [.invoke(.resume(sessionID: "h2", cwd: "/Users/example/demo/web"))], "\(columns)")
            XCTAssertEqual(click(&state, key, count: 3), [.focusList], "\(columns)")
            XCTAssertEqual(click(&state, key, count: 4), [.focusList], "\(columns)")
            XCTAssertEqual(state.selection?.key, key, "\(columns)")
            // A new sequence: a single click on the selected row keeps it.
            XCTAssertEqual(click(&state, key, count: 1), [.focusList])
            XCTAssertEqual(state.selection?.key, key, "\(columns)")
        }
    }

    /// A press the system counts as the second click but that lands on
    /// another row is a plain click on that row (no Jump / Resume); a
    /// second click on that row then is a double-click there.
    func testSecondClickOnAnotherRowIsAPlainClick() {
        for columns in [PaneSetup.listOnly, .right] {
            var state = populated(columns: columns)
            click(&state, .conversation(sessionID: "h1"), count: 1)
            let onOther = click(&state, .conversation(sessionID: "h2"), count: 2)
            XCTAssertEqual(onOther, columns == .right ? [.focusList, .loadConversation(sessionID: "h2")] : [.focusList],
                           "\(columns)")
            XCTAssertEqual(state.selection?.key, .conversation(sessionID: "h2"), "\(columns)")
            XCTAssertEqual(click(&state, .conversation(sessionID: "h2"), count: 3),
                           [.focusList, .invoke(.resume(sessionID: "h2", cwd: "/Users/example/demo/web"))],
                           "\(columns): the next click on the same row completes a double-click there")
        }
    }

    /// A press that reached no row (empty space, a button, the star) ends
    /// the click sequence: a following press with click count 2 on a row is
    /// a plain click.
    func testPressOutsideTheRowsBreaksTheSequence() {
        var state = populated()
        let key = UnifiedRowKey.conversation(sessionID: "h1")
        click(&state, key, count: 1)
        state.handle(.pointerDown(surfaceKey: true, clickCount: 2, pressedAt: nil))
        // No row click for that press; the next press counts 3.
        XCTAssertEqual(click(&state, key, count: 3), [.focusList], "a plain click on the selected row")
    }

    /// The `SurfaceKeyAtPress` decision: a key status gained at or after the
    /// press's own time was gained by that click.
    func testSurfaceKeyAtPress() {
        let cases: [(name: String, isKeyNow: Bool, becameKeyAt: TimeInterval?, pressedAt: TimeInterval, expected: Bool)] = [
            ("not key", false, nil, 100, false),
            ("not key, became key earlier", false, 50, 100, false),
            ("key since before the press", true, 99.5, 100, true),
            ("key, time unknown", true, nil, 100, true),
            ("became key at the press time", true, 100, 100, false),
            ("became key after the press (activation)", true, 100.02, 100, false),
        ]
        for testCase in cases {
            XCTAssertEqual(SurfaceKeyAtPress.wasKey(isKeyNow: testCase.isKeyNow, becameKeyAt: testCase.becameKeyAt,
                                                    pressedAt: testCase.pressedAt),
                           testCase.expected, testCase.name)
        }
    }

    func testRowClickTwoColumnsShowsTheConversation() {
        var state = populated(columns: .right)
        let effects = state.handle(.rowClicked(.running(target: "t2")))
        XCTAssertEqual(state.selection?.key, .running(target: "t2"))
        XCTAssertEqual(effects, [.focusList, .loadConversation(sessionID: "s2")])
        // Re-clicking the shown conversation keeps it (nothing to load).
        XCTAssertEqual(state.handle(.rowClicked(.running(target: "t2"))), [.focusList])
        XCTAssertEqual(state.selection?.key, .running(target: "t2"))
    }

    func testRowClickOnUnknownKeyIsIgnored() {
        var state = populated()
        XCTAssertEqual(state.handle(.rowClicked(.conversation(sessionID: "nope"))), [])
        XCTAssertNil(state.selection)
    }

    /// §4.5 "row click": a row with an empty session_id is selected like
    /// any other row (nothing to load).
    func testRowClickSelectsARowWithoutSessionID() {
        var state = UnifiedListState(home: UL.home, now: UL.now)
        state.handle(.agentsUpdated([UL.agent("t", status: .waiting, session: "", message: "Permission")]))
        XCTAssertEqual(state.handle(.rowClicked(.running(target: "t"))), [.focusList])
        XCTAssertEqual(state.selection, RowSelection(key: .running(target: "t"), sessionID: ""))
        XCTAssertEqual(state.listBottomPanel?.buttons?.branch.isEnabled, false)
        XCTAssertEqual(state.listBottomPanel?.buttons?.primary.isEnabled, true)
    }

    // MARK: - Keys: Enter from the search field, key hints

    /// §4.6 "search field": Enter in the search field runs the search and
    /// leaves the list alone — no first row is selected, with or without
    /// rows, in both layouts; focus stays in the search field.
    func testEnterInTheSearchFieldSearchesAndLeavesTheList() {
        for columns in [PaneSetup.listOnly, .right] {
            for empty in [false, true] {
                let name = "\(columns), empty: \(empty)"
                var state = empty ? UnifiedListState(home: UL.home, now: UL.now) : populated(columns: columns)
                state.apply(columns)
                state.handle(.searchFieldFocusChanged(true))
                let context = state.keyContext(isPopover: true, hasMarkedText: false)
                let decision = UnifiedListKeys.decide(key: .returnKey, modifiers: [], context: context)
                XCTAssertEqual(decision, .perform(.submitSearch), name)
                XCTAssertEqual(state.perform(.submitSearch), [.submitSearch], name)
                XCTAssertNil(state.selection, name)
                XCTAssertTrue(state.isSearchFieldFocused, name)
            }
        }
    }

    /// §4.5 "global hotkey" / §8.66: opened (or raised) by the hotkey, the
    /// list takes focus and the selection does not change (no selection
    /// stays none); no rows: the search field. The pane setup does not
    /// matter.
    func testOpenedByHotKeyFocusRule() {
        struct Case {
            let name: String
            let preselected: UnifiedRowKey?
            let empty: Bool
            let expectedSelection: UnifiedRowKey?
            let expectedEffects: [UnifiedListEffect]
        }
        let cases = [
            Case(name: "a selection", preselected: .conversation(sessionID: "h2"), empty: false,
                 expectedSelection: .conversation(sessionID: "h2"), expectedEffects: [.focusList]),
            Case(name: "no selection", preselected: nil, empty: false,
                 expectedSelection: nil, expectedEffects: [.focusList]),
            Case(name: "no rows", preselected: nil, empty: true,
                 expectedSelection: nil, expectedEffects: [.focusSearchField]),
        ]
        for setup in PaneSetup.allCases {
            for testCase in cases {
                let name = "\(setup), \(testCase.name)"
                var state = testCase.empty ? UnifiedListState(home: UL.home, now: UL.now) : populated(columns: setup)
                state.apply(setup)
                if let preselected = testCase.preselected {
                    state.handle(.rowClicked(preselected))
                }
                // The tray click's open focused the search field before.
                state.handle(.searchFieldFocusChanged(true))
                let effects = state.handle(.openedByHotKey)
                XCTAssertEqual(state.selection?.key, testCase.expectedSelection, name)
                XCTAssertEqual(state.paneSize, setup.paneSize, "\(name): the pane step stays")
                XCTAssertEqual(effects, testCase.expectedEffects, name)
            }
        }
    }

    /// §4.5 "popover" / "window": opened by `Open in window` / `Open in
    /// popover`, the focus is that of an ordinary open — the search field,
    /// with or without a selection, in both layouts and every step. The
    /// selection never changes.
    func testOpenedBySurfaceSwitchFocusRule() {
        let row = UnifiedRowKey.conversation(sessionID: "h2")
        for setup in PaneSetup.allCases {
            for preselected in [row, nil] {
                let name = "\(setup), \(String(describing: preselected))"
                var state = populated(columns: setup)
                if let preselected {
                    state.handle(.rowClicked(preselected))
                }
                state.handle(.searchFieldFocusChanged(false))
                let effects = state.handle(.openedBySurfaceSwitch)
                XCTAssertEqual(state.selection?.key, preselected, name)
                XCTAssertEqual(effects, [.focusSearchField], name)
            }
        }
    }

    /// While a just-ended Running row awaits the refetch the selection
    /// stays (not listed) and its buttons are disabled: Enter with list
    /// focus does nothing.
    func testEnterWhileAwaitingKeepsTheSelection() {
        var state = populated()
        state.handle(.rowClicked(.running(target: "t2")))
        state.handle(.agentsUpdated([UL.agent("t1", session: "s1", createdAt: 20)]))
        XCTAssertTrue(state.isAwaitingRefetch)
        let context = state.keyContext(isPopover: true, hasMarkedText: false)
        XCTAssertEqual(UnifiedListKeys.decide(key: .returnKey, modifiers: [], context: context), .ignore)
        XCTAssertEqual(state.selection?.key, .running(target: "t2"))
    }

    /// The search field's keys reach the app as effects: Enter runs the
    /// search, ↑ / ↓ browse the search history (§4.6 "search field").
    func testSearchFieldCommandsBecomeEffects() {
        var state = populated()
        XCTAssertEqual(state.perform(.submitSearch), [.submitSearch])
        XCTAssertEqual(state.perform(.olderSearchHistory), [.browseSearchHistory(older: true)])
        XCTAssertEqual(state.perform(.newerSearchHistory), [.browseSearchHistory(older: false)])
        XCTAssertNil(state.selection, "the list is not touched")
    }

    /// §4.5 "key hints": `↑↓ Move` with list focus; `↩ Search` and `↑↓
    /// History` while the search field has focus.
    /// §4.6 "bottom panel": the buttons are shown while a row is selected
    /// and the search field does not have focus, in both layouts (otherwise
    /// the panel keeps its height — the view draws placeholders). The panel
    /// orders Branch, then the primary button.
    func testHintsAndBottomPanelButtonsFollowFocus() {
        struct Case {
            let name: String
            let columns: PaneSetup
            let select: Bool
            let searchFieldFocused: Bool
            let expected: [KeyHint]
        }
        let cases = [
            Case(name: "minimized, no selection, list focus", columns: .listOnly, select: false, searchFieldFocused: false,
                 expected: [.move]),
            Case(name: "minimized, no selection, search field", columns: .listOnly, select: false, searchFieldFocused: true,
                 expected: [.search, .history, .list]),
            Case(name: "minimized, selection, list focus", columns: .listOnly, select: true, searchFieldFocused: false,
                 expected: [.move]),
            Case(name: "minimized, selection, search field", columns: .listOnly, select: true, searchFieldFocused: true,
                 expected: [.search, .history, .list]),
            Case(name: "right, selection, list focus", columns: .right, select: true, searchFieldFocused: false,
                 expected: [.move]),
            Case(name: "right, no selection, search field", columns: .right, select: false, searchFieldFocused: true,
                 expected: [.search, .history, .list]),
            Case(name: "right, selection, search field", columns: .right, select: true, searchFieldFocused: true,
                 expected: [.search, .history, .list]),
            Case(name: "right, no selection, list focus", columns: .right, select: false, searchFieldFocused: false,
                 expected: [.move]),
        ]
        for testCase in cases {
            var state = populated(columns: testCase.columns)
            if testCase.select {
                state.handle(.rowClicked(.conversation(sessionID: "h1")))
            }
            XCTAssertEqual(state.handle(.searchFieldFocusChanged(testCase.searchFieldFocused)), [], testCase.name)
            XCTAssertEqual(state.isSearchFieldFocused, testCase.searchFieldFocused, testCase.name)
            XCTAssertEqual(state.footerHints, testCase.expected, testCase.name)
            let showsButtons = testCase.select && !testCase.searchFieldFocused
            if testCase.columns == .listOnly {
                XCTAssertEqual(state.listBottomPanel?.hints, testCase.expected, testCase.name)
                XCTAssertEqual(state.listBottomPanel?.buttons != nil, showsButtons, testCase.name)
                XCTAssertEqual(BottomPanelModel.slots, [.branch, .primary], testCase.name)
            } else if testCase.select {
                // The right column's panel: no hints, buttons with list focus only.
                guard case .conversation(let pane) = state.paneContent else { return XCTFail("expected a pane") }
                XCTAssertEqual(pane.bottomPanel.hints, [], testCase.name)
                XCTAssertEqual(pane.bottomPanel.buttons != nil, showsButtons, testCase.name)
                XCTAssertNil(state.listBottomPanel, testCase.name)
            } else {
                XCTAssertEqual(state.paneContent, .noSelection, testCase.name)
            }
            // The focus report changes no selection.
            XCTAssertEqual(state.selection?.key, testCase.select ? .conversation(sessionID: "h1") : nil, testCase.name)
        }
    }

    func testRowWithoutSessionIDOpensButLoadsNothing() {
        var state = UnifiedListState(home: UL.home, now: UL.now)
        state.handle(.agentsUpdated([UL.agent(
            "t", status: .waiting, session: "", cwd: "/Users/example/work/demo/api", message: "Permission")]))
        state.handle(.paneSizeChanged(.minimized))
        let effects = state.showPane(.running(target: "t"))
        XCTAssertEqual(effects, [.focusList, .persistPaneSize(.normal)], "nothing to load")
        XCTAssertTrue(state.isConversationPaneVisible)
        guard case .conversation(let pane) = state.paneContent else { return XCTFail("expected a pane") }
        XCTAssertFalse(pane.showsMessages)
        XCTAssertEqual(pane.title, "Permission")
        // §4.6 / §4.5 "row click": line 1 is the row's label, line 2 the
        // row's title text.
        XCTAssertEqual(pane.labelAndElapsed, "demo/api \u{00B7} 4m ago")
        XCTAssertEqual(pane.branchButton.isEnabled, false)
        XCTAssertEqual(pane.primaryButton.isEnabled, true)
    }

    /// §4.5 "bottom pane": while the band of a minimized pane is pressed,
    /// the pane shows its content (and loads the conversation), so a drag
    /// that opens it shows the title row and the messages as it grows.
    func testAPressedMinimizedBandShowsThePaneContent() {
        var state = populated()
        state.showPane(.conversation(sessionID: "h2"))
        state.handle(.paneSizeChanged(.minimized))
        XCTAssertEqual(state.paneContent, .hidden)
        XCTAssertFalse(state.isConversationPaneVisible)

        let effects = state.handle(.paneBandPressChanged(true))
        XCTAssertEqual(effects, [.loadConversation(sessionID: "h2")])
        XCTAssertTrue(state.isConversationPaneVisible)
        guard case .conversation = state.paneContent else { return XCTFail("expected the pane's content") }
        XCTAssertEqual(state.paneSize, .minimized, "the press alone changes no step")

        XCTAssertEqual(state.handle(.paneBandPressChanged(false)), [], "released at the minimized step")
        XCTAssertEqual(state.paneContent, .hidden)
    }

    /// A drag released in the normal step keeps the content without
    /// loading the conversation again.
    func testABandDragThatOpensThePaneLoadsOnce() {
        var state = populated()
        state.showPane(.conversation(sessionID: "h2"))
        state.handle(.paneSizeChanged(.minimized))
        state.handle(.paneBandPressChanged(true))
        let release = state.handle(.paneSizeChanged(.normal)) + state.handle(.paneBandPressChanged(false))
        XCTAssertEqual(release, [.persistPaneSize(.normal)])
        guard case .conversation = state.paneContent else { return XCTFail("expected the pane's content") }
    }

    // MARK: - Search changes

    func testSearchKeepsTheSelectionWhileItIsInTheResults() {
        var state = populated()
        state.showPane(.conversation(sessionID: "h2"))
        let effects = state.handle(.historyDelivered([UL.summary("h2"), UL.summary("h3")], isFiltered: true))
        XCTAssertEqual(state.selection?.key, .conversation(sessionID: "h2"))
        XCTAssertEqual(effects, [], "the pane is not reloaded")
    }

    func testSearchDropsTheSelectionWhenItLeavesTheResults() {
        var state = populated()
        state.showPane(.conversation(sessionID: "h2"))
        let effects = state.handle(.historyDelivered([UL.summary("h3")], isFiltered: true))
        XCTAssertNil(state.selection)
        XCTAssertEqual(effects, [])
        XCTAssertEqual(state.paneContent, .noSelection)
        XCTAssertEqual(state.footerHints, [.move])
    }

    func testSearchDropsASelectedRunningRowNotInTheResults() {
        var state = populated(columns: .right)
        state.handle(.rowClicked(.running(target: "t1")))
        state.handle(.historyDelivered([UL.summary("s2")], isFiltered: true))
        XCTAssertNil(state.selection)
        XCTAssertEqual(state.paneContent, .noSelection)
    }

    func testRefetchThatDropsTheShownConversationShowsNoSelection() {
        var state = populated()
        state.showPane(.conversation(sessionID: "h3"))
        state.handle(.historyDelivered([UL.summary("h1"), UL.summary("h2")], isFiltered: false))
        XCTAssertNil(state.selection)
        XCTAssertEqual(state.paneContent, .noSelection)
    }

    func testFullBuildHidesHistoryAndDropsAHistorySelection() {
        var state = populated(columns: .right)
        state.handle(.rowClicked(.conversation(sessionID: "h1")))
        state.handle(.fullBuildChanged(true))
        XCTAssertEqual(state.recentRows, [])
        XCTAssertEqual(state.runningRows.count, 2, "Running does not wait for the index")
        XCTAssertNil(state.selection)
    }

    // MARK: - A selected Running row ends (§4.5)

    func testEndedRunningRowCarriesOverToHistory() {
        var state = populated()
        state.showPane(.running(target: "t2"))

        let removal = state.handle(.agentsUpdated([UL.agent("t1", session: "s1", createdAt: 20)]))
        XCTAssertEqual(removal, UL.endedRowRefetches)
        XCTAssertTrue(state.isAwaitingRefetch)
        XCTAssertEqual(state.selection?.key, .running(target: "t2"), "unchanged until the refetch completes")
        guard case .conversation(let pane) = state.paneContent else { return XCTFail("expected a pane") }
        XCTAssertFalse(pane.primaryButton.isEnabled)
        XCTAssertFalse(pane.branchButton.isEnabled)
        XCTAssertEqual(state.perform(.primary), [])
        XCTAssertEqual(state.handle(.moveDown), [], "arrows wait for the refetch (assumption)")

        let delivered = state.handle(.historyDelivered(
            [UL.summary("s2", cwd: "/Users/example/demo/api"), UL.summary("s1", live: true), UL.summary("h1")],
            isFiltered: false))
        XCTAssertFalse(state.isAwaitingRefetch)
        XCTAssertEqual(state.selection, RowSelection(key: .conversation(sessionID: "s2"), sessionID: "s2"))
        XCTAssertEqual(delivered, [], "same conversation: the pane is not reloaded")
        guard case .conversation(let after) = state.paneContent else { return XCTFail("expected a pane") }
        XCTAssertEqual(after.primaryButton.kind, .resume)
        XCTAssertTrue(after.primaryButton.isEnabled)
    }

    func testEndedRunningRowWithoutHistoryMatchDeselects() {
        var state = populated()
        state.showPane(.running(target: "t2"))
        state.handle(.agentsUpdated([UL.agent("t1", session: "s1", createdAt: 20)]))
        state.handle(.historyDelivered([UL.summary("h1")], isFiltered: false))
        XCTAssertNil(state.selection)
        XCTAssertFalse(state.isAwaitingRefetch)
    }

    func testEndedRunningRowWithFailedRefetchDeselects() {
        var state = populated(columns: .right)
        state.handle(.rowClicked(.running(target: "t2")))
        state.handle(.agentsUpdated([UL.agent("t1", session: "s1", createdAt: 20)]))
        XCTAssertTrue(state.isAwaitingRefetch)
        state.handle(.historyFetchFailed)
        XCTAssertNil(state.selection)
        XCTAssertEqual(state.paneContent, .noSelection)
    }

    func testFailedFetchWithoutPendingKeepsEverything() {
        var state = populated()
        state.handle(.rowClicked(.conversation(sessionID: "h1")))
        let before = state
        XCTAssertEqual(state.handle(.historyFetchFailed), [])
        XCTAssertEqual(state, before)
    }

    func testEndedRunningRowWithoutSessionIDDeselectsAtOnce() {
        var state = UnifiedListState(home: UL.home, now: UL.now)
        state.handle(.agentsUpdated([UL.agent("t", session: "")]))
        state.handle(.rowClicked(.running(target: "t")))
        let effects = state.handle(.agentsUpdated([]))
        XCTAssertEqual(effects, UL.endedRowRefetches)
        XCTAssertNil(state.selection)
        XCTAssertFalse(state.isAwaitingRefetch)
    }

    func testRemovalOfAnUnselectedRowRefetchesWithoutTouchingTheSelection() {
        var state = populated()
        state.handle(.rowClicked(.conversation(sessionID: "h1")))
        let effects = state.handle(.agentsUpdated([UL.agent("t2", session: "s2", createdAt: 10)]))
        XCTAssertEqual(effects, UL.endedRowRefetches)
        XCTAssertEqual(state.selection?.key, .conversation(sessionID: "h1"))
        XCTAssertFalse(state.isAwaitingRefetch)
    }

    func testStatusChangeDoesNotRefetchOrMove() {
        var state = populated()
        state.handle(.rowClicked(.running(target: "t1")))
        let effects = state.handle(.agentsUpdated([
            UL.agent("t1", status: .working, session: "s1", createdAt: 20),
            UL.agent("t2", session: "s2", createdAt: 10),
        ]))
        XCTAssertEqual(effects, [])
        XCTAssertEqual(state.selection?.key, .running(target: "t1"))
        XCTAssertEqual(state.runningRows.map(\.id), [.running(target: "t1"), .running(target: "t2")])
    }

    /// §4.5: a selected History row whose conversation moves to Running
    /// (after Resume, for example) keeps the selection and the pane,
    /// matched by session_id; the pane is not reloaded.
    func testHistoryRowMovingToRunningKeepsSelectionAndPane() {
        let cases: [(setup: PaneSetup, filtered: Bool)] =
            PaneSetup.allCases.map { ($0, false) } + [(.bottom, true)]
        for (setup, filtered) in cases {
            let name = "\(setup)\(filtered ? ", searching" : "")"
            var state = populated(columns: setup)
            if filtered {
                state.handle(.historyDelivered([UL.summary("s1", live: true), UL.summary("h1")], isFiltered: true))
            }
            state.handle(.rowClicked(.conversation(sessionID: "h1")))
            let effects = state.handle(.agentsUpdated([
                UL.agent("t1", session: "s1", createdAt: 20),
                UL.agent("t2", session: "s2", createdAt: 10),
                UL.agent("t9", session: "h1", createdAt: 30),
            ]))
            XCTAssertEqual(state.selection, RowSelection(key: .running(target: "t9"), sessionID: "h1"), name)
            XCTAssertEqual(state.paneSize, setup.paneSize, name)
            XCTAssertEqual(effects, [], "\(name): same conversation, no reload")
            XCTAssertFalse(state.recentRows.contains { $0.sessionID == "h1" }, name)
            XCTAssertEqual(state.selectedRow?.primaryButton.kind, .jump, name)
            XCTAssertEqual(state.footerHints, [.move], name)
        }
    }

    /// The carry-over needs a Running row: an agent with an unknown status
    /// produces none, so the History row stays (and stays selected).
    func testHistoryRowWithUnknownStatusAgentStaysSelected() {
        var state = populated()
        state.showPane(.conversation(sessionID: "h1"))
        state.handle(.agentsUpdated([
            UL.agent("t1", session: "s1", createdAt: 20),
            UL.agent("t2", session: "s2", createdAt: 10),
            UL.agent("t9", status: .unknown, session: "h1", createdAt: 30),
        ]))
        XCTAssertEqual(state.selection?.key, .conversation(sessionID: "h1"))
    }

    // MARK: - Layout changes (§4.5 "pane layout")

    func testSwitchingTheLayoutKeepsTheConversation() {
        var state = populated(columns: .bottom)
        state.handle(.rowClicked(.conversation(sessionID: "h3")))
        XCTAssertEqual(state.handle(.layoutChanged(.right)), [], "no reload")
        XCTAssertEqual(state.layout, .right)
        XCTAssertEqual(state.selection?.key, .conversation(sessionID: "h3"))
        XCTAssertNil(state.listBottomPanel, "the right layout's panel is in the pane")
        XCTAssertEqual(state.handle(.layoutChanged(.bottom)), [])
        XCTAssertNotNil(state.listBottomPanel)
    }

    /// A maximized bottom pane covers the list: switching to the right
    /// layout shows it again with the selection in view.
    func testSwitchingFromAMaximizedPaneBringsTheListBack() {
        var state = populated(columns: .bottom)
        state.handle(.rowClicked(.conversation(sessionID: "h3")))
        state.handle(.paneSizeChanged(.maximized))
        XCTAssertEqual(state.handle(.layoutChanged(.right)), [.scrollSelectionIntoView])
        XCTAssertTrue(state.isListVisible)
    }

    /// A minimized bottom pane shows nothing: the right layout always shows
    /// the conversation, so switching loads it.
    func testSwitchingFromAMinimizedPaneLoadsTheConversation() {
        var state = populated()
        state.handle(.rowClicked(.conversation(sessionID: "h2")))
        XCTAssertEqual(state.paneContent, .hidden)
        XCTAssertEqual(state.handle(.layoutChanged(.right)), [.loadConversation(sessionID: "h2")])
        XCTAssertTrue(state.isConversationPaneVisible)
    }

    func testSameLayoutIsANoOp() {
        var state = populated(columns: .bottom)
        state.handle(.rowClicked(.conversation(sessionID: "h1")))
        XCTAssertEqual(state.handle(.layoutChanged(.bottom)), [])
    }

    // MARK: - Conversation pane model

    func testConversationPaneModel() {
        for setup in [PaneSetup.bottom, .right] {
            var state = populated(columns: setup)
            state.handle(.rowClicked(.running(target: "t1")))
            guard case .conversation(let pane) = state.paneContent else { return XCTFail("expected a pane") }
            XCTAssertTrue(pane.showsButtons, "\(setup)")
            XCTAssertEqual(pane.primaryButton.kind, .jump, "\(setup)")
            XCTAssertEqual(pane.bottomPanel.hints, [], "\(setup): the pane's panel has no hints")
        }
    }

    // MARK: - Bottom panel (§4.6 "bottom panel", §4.5 "fixed footer")

    /// The bottom layout's panel under the list and the pane: the list's
    /// key hints on the left, the selected row's buttons on the right, none
    /// while nothing is selected. The right layout has no such panel (the
    /// list column shows the key hints only; the buttons are in the pane).
    func testBottomLayoutPanel() {
        let resumeH1 = RowButton(kind: .resume, invocation: .resume(sessionID: "h1", cwd: "/Users/example/demo/web"), tooltip: "Resume")
        let branchH1 = RowButton(kind: .branch, invocation: .branch(sessionID: "h1", cwd: "/Users/example/demo/web"), tooltip: "Branch")
        let jumpT2 = RowButton(kind: .jump, invocation: .jump(target: "t2"), tooltip: "Jump")
        let branchS2 = RowButton(kind: .branch, invocation: .branch(sessionID: "s2", cwd: "/Users/example/demo/api"), tooltip: "Branch")
        let liveJump = RowButton(kind: .jump, invocation: nil, tooltip: RowButton.untrackedRunningTooltip)
        let branchLive = RowButton(kind: .branch, invocation: .branch(sessionID: "live", cwd: "/Users/example/demo/web"), tooltip: "Branch")
        struct Case {
            let name: String
            let columns: PaneSetup
            let selected: UnifiedRowKey?
            /// End the selected Running row t2 (awaiting the refetch).
            let endSelectedRunningRow: Bool
            let expected: BottomPanelModel?
        }
        let cases = [
            Case(name: "minimized, no selection", columns: .listOnly, selected: nil, endSelectedRunningRow: false,
                 expected: BottomPanelModel(hints: [.move], buttons: nil)),
            Case(name: "minimized, Running row", columns: .listOnly, selected: .running(target: "t2"), endSelectedRunningRow: false,
                 expected: BottomPanelModel(hints: [.move],
                                            buttons: BottomPanelButtons(primary: jumpT2, branch: branchS2))),
            Case(name: "minimized, History row", columns: .listOnly, selected: .conversation(sessionID: "h1"), endSelectedRunningRow: false,
                 expected: BottomPanelModel(hints: [.move],
                                            buttons: BottomPanelButtons(primary: resumeH1, branch: branchH1))),
            Case(name: "minimized, disabled primary (live in History)", columns: .listOnly, selected: .conversation(sessionID: "live"),
                 endSelectedRunningRow: false,
                 expected: BottomPanelModel(hints: [.move],
                                            buttons: BottomPanelButtons(primary: liveJump, branch: branchLive))),
            Case(name: "minimized, pending refetch", columns: .listOnly, selected: .running(target: "t2"), endSelectedRunningRow: true,
                 expected: BottomPanelModel(hints: [.move],
                                            buttons: BottomPanelButtons(primary: jumpT2.disabled(), branch: branchS2.disabled()))),
            Case(name: "right, no selection", columns: .right, selected: nil, endSelectedRunningRow: false, expected: nil),
            Case(name: "right, History row", columns: .right, selected: .conversation(sessionID: "h1"), endSelectedRunningRow: false,
                 expected: nil),
        ]
        for testCase in cases {
            var state = populated(columns: testCase.columns)
            state.handle(.historyDelivered(
                [UL.summary("s1", live: true), UL.summary("h1"), UL.summary("live", live: true)],
                isFiltered: false))
            if let selected = testCase.selected {
                state.handle(.rowClicked(selected))
            }
            if testCase.endSelectedRunningRow {
                state.handle(.agentsUpdated([UL.agent("t1", session: "s1", createdAt: 20)]))
                XCTAssertTrue(state.isAwaitingRefetch, testCase.name)
            }
            XCTAssertEqual(state.listBottomPanel, testCase.expected, testCase.name)
            if testCase.columns == .listOnly {
                XCTAssertEqual(state.paneContent, .hidden, "\(testCase.name): the pane stays minimized")
            }
        }
    }

    /// §4.6 "bottom panel": the buttons show while a row is selected and the
    /// search field does not have focus.
    func testBottomPanelShowsButtonsRule() {
        XCTAssertFalse(BottomPanelModel.showsButtons(hasSelection: false, searchFieldFocused: false))
        XCTAssertTrue(BottomPanelModel.showsButtons(hasSelection: true, searchFieldFocused: false))
        XCTAssertFalse(BottomPanelModel.showsButtons(hasSelection: false, searchFieldFocused: true))
        XCTAssertFalse(BottomPanelModel.showsButtons(hasSelection: true, searchFieldFocused: true))
    }

    /// The right layout's pane panel follows the same rule, without hints;
    /// it shows the same buttons the bottom layout's panel does.
    func testPaneBottomPanel() {
        var two = populated(columns: .right)
        two.handle(.rowClicked(.conversation(sessionID: "h1")))
        guard case .conversation(let right) = two.paneContent else { return XCTFail("expected the pane") }
        XCTAssertEqual(right.bottomPanel, BottomPanelModel(
            hints: [],
            buttons: BottomPanelButtons(primary: right.primaryButton, branch: right.branchButton)))
        XCTAssertEqual(right.bottomPanel.buttons?.primary.kind, .resume)
        XCTAssertEqual(two.footerHints, [.move], "the list column keeps the key hints")
        two.handle(.searchFieldFocusChanged(true))
        guard case .conversation(let focused) = two.paneContent else { return XCTFail("expected the pane") }
        XCTAssertNil(focused.bottomPanel.buttons, "the buttons hide while the search field has focus")
        two.handle(.searchFieldFocusChanged(false))

        var bottom = populated(columns: .bottom)
        bottom.handle(.rowClicked(.conversation(sessionID: "h1")))
        XCTAssertEqual(bottom.listBottomPanel?.buttons, right.bottomPanel.buttons,
                       "both layouts show the same buttons")
    }

    // MARK: - Focus search, stars, clock, perform

    func testFocusSearchKeepsThePane() {
        var state = populated()
        state.showPane(.conversation(sessionID: "h1"))
        XCTAssertEqual(state.handle(.focusSearch), [.focusSearchField])
        XCTAssertEqual(state.paneSize, .normal)
    }

    func testStarToggleMovesTheRowBetweenSectionsWithoutSelecting() {
        var state = populated()
        let effects = state.handle(.starToggled(sessionID: "h3"))
        XCTAssertEqual(effects, [.sendMark(.star(sessionID: "h3", position: .bottom))])
        XCTAssertNil(state.selection)
        XCTAssertEqual(state.starredRows.map(\.sessionID), ["h3"])
        XCTAssertEqual(state.recentRows.map(\.sessionID), ["h1", "h2"])
        state.handle(.starToggled(sessionID: "h3"))
        XCTAssertEqual(state.starredRows.map(\.sessionID), [])
        XCTAssertEqual(state.recentRows.map(\.sessionID), ["h1", "h2", "h3"])
    }

    func testStarToggleKeepsAnExistingSelection() {
        var state = populated()
        state.showPane(.conversation(sessionID: "h1"))
        state.handle(.starToggled(sessionID: "h2"))
        XCTAssertEqual(state.selection?.key, .conversation(sessionID: "h1"))
    }

    func testClockTickUpdatesElapsedOnly() {
        var state = populated()
        state.handle(.rowClicked(.running(target: "t1")))
        XCTAssertEqual(state.runningRows.first?.elapsedText, "4m")
        XCTAssertEqual(state.handle(.clockTicked(now: UL.now + 60)), [])
        XCTAssertEqual(state.runningRows.first?.elapsedText, "5m")
        XCTAssertEqual(state.runningRows.first?.labelLine, "demo/api", "the label line carries no elapsed time")
        XCTAssertEqual(state.selection?.key, .running(target: "t1"))
    }

    func testPerformMapsCommandsToEffects() {
        var state = populated()
        XCTAssertEqual(state.perform(.primary), [], "no selection: nothing")
        XCTAssertEqual(state.perform(.branch), [])
        state.showPane(.conversation(sessionID: "h1"))
        XCTAssertEqual(state.perform(.primary), [.invoke(.resume(sessionID: "h1", cwd: "/Users/example/demo/web"))])
        XCTAssertEqual(state.perform(.branch), [.invoke(.branch(sessionID: "h1", cwd: "/Users/example/demo/web"))])
        XCTAssertEqual(state.perform(.nextMatch), [.nextMatch])
        XCTAssertEqual(state.perform(.previousMatch), [.previousMatch])
        XCTAssertEqual(state.perform(.closePopover), [.closePopover])
        XCTAssertEqual(state.perform(.increaseTextSize), [.increaseTextSize])
        XCTAssertEqual(state.perform(.decreaseTextSize), [.decreaseTextSize])
        XCTAssertEqual(state.perform(.resetTextSize), [.resetTextSize])
        XCTAssertEqual(state.perform(.focusSearch), [.focusSearchField])
        XCTAssertEqual(state.perform(.focusList), [.focusList], "Tab in the search field")
        state.handle(.rowClicked(.running(target: "t2")))
        XCTAssertEqual(state.perform(.primary), [.invoke(.jump(target: "t2"))])
    }

    func testKeyContextReflectsTheState() {
        var state = populated(columns: .right)
        XCTAssertEqual(state.keyContext(isPopover: false, hasMarkedText: false), ListKeyContext(
            layout: .right, searchFieldFocused: false, hasRows: true,
            hasSelection: false, primaryEnabled: false, branchEnabled: false,
            conversationPaneVisible: false, isPopover: false, hasMarkedText: false))
        state.handle(.rowClicked(.conversation(sessionID: "h1")))
        state.handle(.searchFieldFocusChanged(true))
        XCTAssertEqual(state.keyContext(isPopover: false, hasMarkedText: true), ListKeyContext(
            layout: .right, searchFieldFocused: true, hasRows: true,
            hasSelection: true, primaryEnabled: true, branchEnabled: true,
            conversationPaneVisible: true, isPopover: false, hasMarkedText: true))
        let empty = UnifiedListState(home: UL.home, now: UL.now)
        XCTAssertFalse(empty.keyContext(isPopover: true, hasMarkedText: false).hasRows)
    }
}

extension UnifiedListState {
    /// Shows a row's conversation in the bottom pane the way the user does
    /// from a minimized pane: a click selects the row (skipped when it is
    /// already selected), then the band click / ⌘↑ opens the pane to the
    /// normal step (§4.5 "bottom pane").
    @discardableResult
    mutating func showPane(_ key: UnifiedRowKey) -> [UnifiedListEffect] {
        var effects: [UnifiedListEffect] = []
        if selection?.key != key {
            effects += handle(.rowClicked(key))
        }
        effects += handle(.paneSizeChanged(.normal))
        return effects
    }
}
