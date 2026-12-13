import XCTest

@testable import ShiibarCcCore

/// Key interpretation (M44 T1; DESIGN.md §4.5 "key operations" table): every
/// table row × focus location (search field / list) × layout × bottom
/// pane shown or minimized × rows present × selection × button enabled/disabled × marked text ×
/// popover/window, checked against an oracle written row by row from the
/// table.
final class UnifiedListKeysTests: XCTestCase {
    private struct KeyCase {
        let name: String
        let key: ListKey
        let modifiers: ListKeyModifiers
    }

    /// One entry per table row (↑ / ↓, ⌘↑ / ⌘↓, → / ←, ⌘G / ⇧⌘G split;
    /// Space, ⇧Space, Page Up and Page Down; typing as a letter, a shifted
    /// letter, an option character and Delete; Tab and ⇧Tab), plus ⇧⌘Enter and ⌥↑ (not
    /// assigned) and the text-size grammar.
    private let tableKeys: [KeyCase] = [
        KeyCase(name: "↑", key: .upArrow, modifiers: []),
        KeyCase(name: "↓", key: .downArrow, modifiers: []),
        KeyCase(name: "⌘↑", key: .upArrow, modifiers: [.command]),
        KeyCase(name: "⌘↓", key: .downArrow, modifiers: [.command]),
        KeyCase(name: "⌥↑", key: .upArrow, modifiers: [.option]),
        KeyCase(name: "Enter", key: .returnKey, modifiers: []),
        KeyCase(name: "⌘Enter", key: .returnKey, modifiers: [.command]),
        KeyCase(name: "⇧⌘Enter", key: .returnKey, modifiers: [.command, .shift]),
        KeyCase(name: "→", key: .rightArrow, modifiers: []),
        KeyCase(name: "←", key: .leftArrow, modifiers: []),
        KeyCase(name: "a", key: .other(charactersIgnoringModifiers: "a"), modifiers: []),
        KeyCase(name: "⇧A", key: .other(charactersIgnoringModifiers: "A"), modifiers: [.shift]),
        KeyCase(name: "⌥a", key: .other(charactersIgnoringModifiers: "a"), modifiers: [.option]),
        KeyCase(name: "Space", key: .other(charactersIgnoringModifiers: " "), modifiers: []),
        KeyCase(name: "⇧Space", key: .other(charactersIgnoringModifiers: " "), modifiers: [.shift]),
        KeyCase(name: "Page Up", key: .other(charactersIgnoringModifiers: "\u{F72C}"), modifiers: []),
        KeyCase(name: "Page Down", key: .other(charactersIgnoringModifiers: "\u{F72D}"), modifiers: []),
        KeyCase(name: "Delete", key: .delete, modifiers: []),
        KeyCase(name: "⌘G", key: .other(charactersIgnoringModifiers: "g"), modifiers: [.command]),
        KeyCase(name: "⇧⌘G", key: .other(charactersIgnoringModifiers: "G"), modifiers: [.command, .shift]),
        KeyCase(name: "⌘F", key: .other(charactersIgnoringModifiers: "f"), modifiers: [.command]),
        KeyCase(name: "⌘R", key: .other(charactersIgnoringModifiers: "r"), modifiers: [.command]),
        KeyCase(name: "Esc", key: .escape, modifiers: []),
        KeyCase(name: "Tab", key: .tab, modifiers: []),
        KeyCase(name: "⇧Tab", key: .tab, modifiers: [.shift]),
        KeyCase(name: "⌘+", key: .other(charactersIgnoringModifiers: "+"), modifiers: [.command, .shift]),
        KeyCase(name: "⌘=", key: .other(charactersIgnoringModifiers: "="), modifiers: [.command]),
        KeyCase(name: "⌘−", key: .other(charactersIgnoringModifiers: "-"), modifiers: [.command]),
        KeyCase(name: "⌘0", key: .other(charactersIgnoringModifiers: "0"), modifiers: [.command]),
    ]

    /// The §4.5 table, transcribed: left column = the search field has
    /// focus, right column = the list has focus. In the search field Enter
    /// searches, ↑ / ↓ browse the search history and ⌘Enter does nothing.
    private func expected(_ name: String, _ c: ListKeyContext) -> ListKeyDecision {
        if c.hasMarkedText { return .passThrough } // everything goes to the input method
        let field = c.searchFieldFocused
        switch name {
        // Search field: the search history (swallowed, no caret move).
        // List: move the selection, in every layout and step (a maximized
        // pane too).
        case "↑", "↓":
            if field { return .perform(name == "↑" ? .olderSearchHistory : .newerSearchHistory) }
            return .perform(name == "↑" ? .moveUp : .moveDown)
        // Search field: text editing (not intercepted). List: the bottom
        // pane one step up / down in the bottom layout; nothing in the right
        // layout.
        case "⌘↑", "⌘↓":
            if field { return .passThrough }
            guard c.layout == .bottom else { return .ignore }
            return .perform(name == "⌘↑" ? .paneStepUp : .paneStepDown)
        // Not assigned.
        case "⌥↑":
            return .passThrough
        case "Enter":
            // Search field: run the search (focus stays in the field).
            if field { return .perform(.submitSearch) }
            // List focus, and focus stays there.
            // No selection: the first row (§8.66); no rows: nothing.
            if !c.hasSelection { return c.hasRows ? .perform(.selectFirstRow) : .ignore }
            // A row the app cannot jump to (its primary is the disabled
            // Jump): show its conversation (§4.5 "key operations").
            if c.primaryShowsConversation { return .perform(.showConversation) }
            // Jump / Resume; nothing with a disabled button.
            return c.primaryEnabled ? .perform(.primary) : .ignore
        case "⌘Enter":
            // Search field: nothing. List: Branch.
            if field { return .ignore }
            return (c.hasSelection && c.branchEnabled) ? .perform(.branch) : .ignore
        case "⇧⌘Enter":
            return .passThrough
        case "→", "←":
            // Search field: caret movement. List: nothing.
            return field ? .passThrough : .ignore
        case "Space", "⇧Space", "Page Up", "Page Down":
            // List: the conversation pane scrolls while it shows a
            // conversation. Search field (and no conversation): as typing
            // or an unassigned key.
            return (!field && c.conversationPaneVisible) ? .passToConversationPane : .passThrough
        case "a", "⇧A", "⌥a", "Delete":
            // Search field: text editing. List: the table assigns nothing;
            // the focused view gets the key unchanged and the app swallows
            // it when no view takes it (`isTyping`).
            return .passThrough
        case "⌘G": return c.conversationPaneVisible ? .perform(.nextMatch) : .ignore
        case "⇧⌘G": return c.conversationPaneVisible ? .perform(.previousMatch) : .ignore
        case "⌘F": return field ? .ignore : .perform(.focusSearch)
        // Search field: focus the list, with or without a selection (with
        // no conversation shown the standard traversal has no other stop).
        // List: the standard focus traversal. ⇧Tab: standard in both.
        case "Tab": return field ? .perform(.focusList) : .passThrough
        case "⇧Tab": return .passThrough
        // Refresh with either focus (§4.6).
        case "⌘R": return .perform(.refresh)
        // The first that applies: in the search field, with text or while a
        // search is active, the text is cleared and the search ends; the
        // Archive view returns to the normal list only; a selection is
        // cleared (with either focus); the popover closes.
        case "Esc":
            if field && (c.hasSearchText || c.isSearchActive) { return .perform(.clearSearchText) }
            if c.isArchiveView { return .perform(.leaveArchiveView) }
            if c.hasSelection { return .perform(.deselect) }
            return c.isPopover ? .perform(.closePopover) : .ignore
        case "⌘+", "⌘=": return .perform(.increaseTextSize)
        case "⌘−": return .perform(.decreaseTextSize)
        case "⌘0": return .perform(.resetTextSize)
        default:
            XCTFail("unknown key \(name)")
            return .passThrough
        }
    }

    /// Every reachable context: the popover is always the bottom layout; the
    /// pane shows a conversation only with a selection and not while the
    /// bottom pane is minimized; a selection needs rows except while a
    /// just-ended Running row awaits the refetch (selected but not listed);
    /// buttons are enabled only with a selection. The selected row's primary
    /// is enabled, disabled, or the disabled Jump of a row the app cannot
    /// jump to (`primaryShowsConversation`, never with an enabled primary).
    private var contexts: [ListKeyContext] {
        var result: [ListKeyContext] = []
        let bools = [false, true]
        for layout in [PaneLayout.bottom, .right] {
            for minimized in (layout == .bottom ? bools : [false]) {
                for hasSelection in bools {
                    for hasRows in bools {
                        let primaryStates: [(enabled: Bool, showsConversation: Bool)] = hasSelection
                            ? [(true, false), (false, false), (false, true)] : [(false, false)]
                        for (primaryEnabled, primaryShowsConversation) in primaryStates {
                            for branchEnabled in (hasSelection ? bools : [false]) {
                                for searchFieldFocused in bools {
                                    for hasMarkedText in bools {
                                        for isPopover in (layout == .bottom ? bools : [false]) {
                                            for isArchiveView in bools {
                                              for hasSearchText in bools {
                                              for isSearchActive in bools {
                                                result.append(ListKeyContext(
                                                    layout: layout,
                                                    searchFieldFocused: searchFieldFocused, hasRows: hasRows,
                                                    hasSelection: hasSelection,
                                                    primaryEnabled: primaryEnabled,
                                                    primaryShowsConversation: primaryShowsConversation,
                                                    branchEnabled: branchEnabled,
                                                    conversationPaneVisible: hasSelection && !minimized,
                                                    isPopover: isPopover,
                                                    hasMarkedText: hasMarkedText, isArchiveView: isArchiveView,
                                                    hasSearchText: hasSearchText,
                                                    isSearchActive: isSearchActive))
                                              }
                                              }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        return result
    }

    func testTableRowsAcrossEveryContext() {
        let all = contexts
        // Per focus × marked text × normal list or Archive view (8
        // combinations), each with and without search text and with and
        // without an active search: per layout and
        // step, no selection 2 row-states + selection 2 × 6 buttons = 14;
        // the bottom layout has 2 steps × 2 surfaces, the right layout 1.
        // Buttons: 3 primary states × Branch enabled / disabled.
        XCTAssertEqual(all.count, (14 * 4 + 14) * 8 * 2 * 2)
        for keyCase in tableKeys {
            for context in all {
                XCTAssertEqual(
                    UnifiedListKeys.decide(key: keyCase.key, modifiers: keyCase.modifiers, context: context),
                    expected(keyCase.name, context),
                    "\(keyCase.name) in \(context)")
            }
        }
    }

    /// §4.5 "key operations": with list focus, Enter on a row whose primary
    /// is the disabled Jump of a row the app cannot jump to shows its
    /// conversation in both layouts; ⌘Enter still runs Branch, or nothing
    /// while Branch is disabled. In the search field Enter searches and
    /// ⌘Enter does nothing instead.
    func testEnterOnARowThatCannotJumpShowsTheConversation() {
        for layout in [PaneLayout.bottom, .right] {
            for branchEnabled in [false, true] {
                let name = "\(layout), Branch enabled: \(branchEnabled)"
                var context = ListKeyContext(
                    layout: layout, searchFieldFocused: false, hasRows: true, hasSelection: true,
                    primaryEnabled: false, primaryShowsConversation: true, branchEnabled: branchEnabled,
                    conversationPaneVisible: true, isPopover: false,
                    hasMarkedText: false)
                XCTAssertEqual(UnifiedListKeys.decide(key: .returnKey, modifiers: [], context: context),
                               .perform(.showConversation), name)
                XCTAssertEqual(UnifiedListKeys.decide(key: .returnKey, modifiers: [.command], context: context),
                               branchEnabled ? .perform(.branch) : .ignore, name)
                context.searchFieldFocused = true
                XCTAssertEqual(UnifiedListKeys.decide(key: .returnKey, modifiers: [], context: context),
                               .perform(.submitSearch), name)
                XCTAssertEqual(UnifiedListKeys.decide(key: .returnKey, modifiers: [.command], context: context),
                               .ignore, name)
                // A disabled primary that is not that Jump (a disabled
                // Resume, the snapshot awaiting the refetch): nothing.
                context.searchFieldFocused = false
                context.primaryShowsConversation = false
                XCTAssertEqual(UnifiedListKeys.decide(key: .returnKey, modifiers: [], context: context), .ignore, name)
            }
        }
    }

    /// §4.5 "key operations": Esc ends an active search from the search
    /// field even when the field is empty (the text was deleted with
    /// Delete); with list focus the search is left alone and Esc goes on
    /// down the order.
    func testEscapeEndsAnActiveSearchFromAnEmptyField() {
        var context = ListKeyContext(
            layout: .bottom, searchFieldFocused: true, hasRows: true, hasSelection: true,
            primaryEnabled: true, branchEnabled: true, conversationPaneVisible: false, isPopover: true,
            hasMarkedText: false, isArchiveView: true, hasSearchText: false, isSearchActive: true)
        XCTAssertEqual(UnifiedListKeys.decide(key: .escape, modifiers: [], context: context),
                       .perform(.clearSearchText))
        context.isSearchActive = false
        XCTAssertEqual(UnifiedListKeys.decide(key: .escape, modifiers: [], context: context),
                       .perform(.leaveArchiveView), "no text, no search: the next step")
        context.isSearchActive = true
        context.searchFieldFocused = false
        XCTAssertEqual(UnifiedListKeys.decide(key: .escape, modifiers: [], context: context),
                       .perform(.leaveArchiveView), "list focus: the search stays")
        context.searchFieldFocused = true
        context.hasMarkedText = true
        XCTAssertEqual(UnifiedListKeys.decide(key: .escape, modifiers: [], context: context), .passThrough,
                       "the input method gets Esc while it composes")
    }

    /// Unassigned keys and modifier combinations pass through in both focus
    /// states.
    func testUnassignedKeysPassThrough() {
        let cases: [(String, ListKey, ListKeyModifiers)] = [
            ("Tab", .other(charactersIgnoringModifiers: "\t"), []),
            ("⇧Tab", .other(charactersIgnoringModifiers: "\u{19}"), [.shift]),
            ("F5 (function-key range)", .other(charactersIgnoringModifiers: "\u{F708}"), []),
            ("Home (function-key range)", .other(charactersIgnoringModifiers: "\u{F729}"), []),
            ("⌥Page Down", .other(charactersIgnoringModifiers: "\u{F72D}"), [.option]),
            ("⌥Space", .other(charactersIgnoringModifiers: " "), [.option]),
            ("a", .other(charactersIgnoringModifiers: "a"), []),
            ("Delete", .delete, []),
            ("empty characters", .other(charactersIgnoringModifiers: ""), []),
            ("nil characters", .other(charactersIgnoringModifiers: nil), []),
            ("⌘C (pane copy)", .other(charactersIgnoringModifiers: "c"), [.command]),
            ("⇧⌘C (copy as Markdown)", .other(charactersIgnoringModifiers: "C"), [.command, .shift]),
            ("⌘A", .other(charactersIgnoringModifiers: "a"), [.command]),
            ("⌃a", .other(charactersIgnoringModifiers: "a"), [.control]),
            ("⌘Delete", .delete, [.command]),
            ("⌃Delete", .delete, [.control]),
            ("⇧Enter", .returnKey, [.shift]),
            ("⌥Enter", .returnKey, [.option]),
            ("⌃⌘Enter", .returnKey, [.command, .control]),
            ("⇧⌘Enter (not assigned)", .returnKey, [.command, .shift]),
            ("⌥↑", .upArrow, [.option]),
            ("⌥↓", .downArrow, [.option]),
            ("⇧↓ (extend text selection)", .downArrow, [.shift]),
            ("⇧⌥↑ (extend text selection)", .upArrow, [.option, .shift]),
            ("⌘⌥↓", .downArrow, [.option, .command]),
            ("⌘→", .rightArrow, [.command]),
            ("⇧←", .leftArrow, [.shift]),
            ("⌥→", .rightArrow, [.option]),
            ("⌘Esc", .escape, [.command]),
            ("⌥⌘G", .other(charactersIgnoringModifiers: "g"), [.command, .option]),
            ("⌥⌘F", .other(charactersIgnoringModifiers: "f"), [.command, .option]),
            ("⇧⌘F", .other(charactersIgnoringModifiers: "F"), [.command, .shift]),
            ("⇧⌘R", .other(charactersIgnoringModifiers: "R"), [.command, .shift]),
            ("⌥⌘R", .other(charactersIgnoringModifiers: "r"), [.command, .option]),
            ("⌃⌘R", .other(charactersIgnoringModifiers: "r"), [.command, .control]),
            ("r", .other(charactersIgnoringModifiers: "r"), []),
        ]
        for searchFieldFocused in [false, true] {
            for layout in [PaneLayout.bottom, .right] {
                let context = ListKeyContext(
                    layout: layout, searchFieldFocused: searchFieldFocused, hasRows: true,
                    hasSelection: true, primaryEnabled: true, branchEnabled: true,
                    conversationPaneVisible: true,
                    isPopover: layout == .bottom, hasMarkedText: false)
                for (name, key, modifiers) in cases {
                    XCTAssertEqual(UnifiedListKeys.decide(key: key, modifiers: modifiers, context: context), .passThrough,
                                   "\(name), search field focused: \(searchFieldFocused), \(layout)")
                }
            }
        }
    }

    /// §4.5 "key operations": ⌘R runs Refresh while the search field has
    /// focus and while the list has focus, in the popover and in the window,
    /// in both layouts; while an input method has uncommitted text it goes
    /// to the input method, like every other key.
    func testCommandRRefreshesInEveryFocusAndLayout() {
        struct Case {
            let name: String
            let layout: PaneLayout
            let searchFieldFocused: Bool
            let hasMarkedText: Bool
            let isPopover: Bool
            let expected: ListKeyDecision
        }
        let cases = [
            Case(name: "popover, search field", layout: .bottom, searchFieldFocused: true,
                 hasMarkedText: false, isPopover: true, expected: .perform(.refresh)),
            Case(name: "popover, list", layout: .bottom, searchFieldFocused: false,
                 hasMarkedText: false, isPopover: true, expected: .perform(.refresh)),
            Case(name: "window right layout, search field", layout: .right, searchFieldFocused: true,
                 hasMarkedText: false, isPopover: false, expected: .perform(.refresh)),
            Case(name: "window right layout, list", layout: .right, searchFieldFocused: false,
                 hasMarkedText: false, isPopover: false, expected: .perform(.refresh)),
            Case(name: "window bottom layout, list", layout: .bottom, searchFieldFocused: false,
                 hasMarkedText: false, isPopover: false, expected: .perform(.refresh)),
            Case(name: "marked text in the search field", layout: .bottom, searchFieldFocused: true,
                 hasMarkedText: true, isPopover: true, expected: .passThrough),
        ]
        for c in cases {
            let context = ListKeyContext(
                layout: c.layout, searchFieldFocused: c.searchFieldFocused, hasRows: true,
                hasSelection: true, primaryEnabled: true, branchEnabled: true,
                conversationPaneVisible: true, isPopover: c.isPopover, hasMarkedText: c.hasMarkedText)
            XCTAssertEqual(UnifiedListKeys.decide(key: .other(charactersIgnoringModifiers: "r"), modifiers: [.command],
                                                  context: context), c.expected, c.name)
        }
    }

    func testMarkedTextPassesEveryKey() {
        for searchFieldFocused in [false, true] {
            let context = ListKeyContext(
                layout: .right, searchFieldFocused: searchFieldFocused, hasRows: true,
                hasSelection: true, primaryEnabled: true, branchEnabled: true,
                conversationPaneVisible: true, isPopover: false, hasMarkedText: true)
            let keys: [ListKey] = [.upArrow, .downArrow, .leftArrow, .rightArrow, .returnKey, .escape, .delete,
                                   .other(charactersIgnoringModifiers: "a")]
            for key in keys {
                XCTAssertEqual(UnifiedListKeys.decide(key: key, modifiers: [], context: context), .passThrough, "\(key)")
            }
            XCTAssertEqual(UnifiedListKeys.decide(key: .returnKey, modifiers: [.command], context: context), .passThrough)
        }
    }

    /// The keys the app swallows with list focus when no view that takes
    /// typing has focus (§4.5 "typing / Delete: nothing" with list focus).
    func testTypingClassification() {
        let typing: [(String, ListKey, ListKeyModifiers)] = [
            ("a", .other(charactersIgnoringModifiers: "a"), []),
            ("⇧A", .other(charactersIgnoringModifiers: "A"), [.shift]),
            ("⌥a", .other(charactersIgnoringModifiers: "a"), [.option]),
            ("Space", .other(charactersIgnoringModifiers: " "), []),
            ("Delete", .delete, []),
            ("⇧Delete", .delete, [.shift]),
        ]
        for (name, key, modifiers) in typing {
            XCTAssertTrue(UnifiedListKeys.isTyping(key: key, modifiers: modifiers), name)
        }
        let notTyping: [(String, ListKey, ListKeyModifiers)] = [
            ("⌘C", .other(charactersIgnoringModifiers: "c"), [.command]),
            ("⌃a", .other(charactersIgnoringModifiers: "a"), [.control]),
            ("⌘Delete", .delete, [.command]),
            ("Tab", .other(charactersIgnoringModifiers: "\t"), []),
            ("Page Down (function-key range)", .other(charactersIgnoringModifiers: "\u{F72D}"), []),
            ("↑", .upArrow, []),
            ("→", .rightArrow, []),
            ("Enter", .returnKey, []),
            ("Esc", .escape, []),
        ]
        for (name, key, modifiers) in notTyping {
            XCTAssertFalse(UnifiedListKeys.isTyping(key: key, modifiers: modifiers), name)
        }
    }

    func testTextInputClassification() {
        for text in ["a", "Z", "1", " ", "\u{00E5}", "\u{3042}", "\u{1F600}"] {
            XCTAssertTrue(UnifiedListKeys.isTextInput(text), text.debugDescription)
        }
        for text in [nil, "", "\t", "\r", "\u{1B}", "\u{7F}", "\u{F700}", "\u{F703}", "\u{F8FF}"] as [String?] {
            XCTAssertFalse(UnifiedListKeys.isTextInput(text), String(describing: text?.debugDescription))
        }
    }

    // MARK: - Key hints (§4.5 "key hints", §4.6 "bottom panel")

    /// §4.5 "key hints": `↑↓ Move` with list focus; `↩ Search`, `↑↓
    /// History` and `⇥ List` while the search field has focus, in both layouts, with or
    /// without a selection (the state tests cover those combinations).
    func testFooterHints() {
        XCTAssertEqual(KeyHints.footer, [.move])
        XCTAssertEqual(KeyHints.hints(searchFieldFocused: false), [.move])
        XCTAssertEqual(KeyHints.hints(searchFieldFocused: true), [.search, .history, .list])
    }

    /// §4.6 "bottom panel": Branch, then the primary button.
    func testBottomPanelSlots() {
        XCTAssertEqual(BottomPanelModel.slots, [.branch, .primary])
    }

    func testHintStrings() {
        XCTAssertEqual(KeyHint.move, KeyHint(key: "↑↓", label: "Move"))
        XCTAssertEqual(KeyHint.search, KeyHint(key: "↩", label: "Search"))
        XCTAssertEqual(KeyHint.history, KeyHint(key: "↑↓", label: "History"))
        XCTAssertEqual(KeyHint.list, KeyHint(key: "⇥", label: "List"))
    }

    /// §4.6 "bottom panel": the shortcut inside each button.
    func testButtonShortcutLabels() {
        XCTAssertEqual(RowButtonKind.resume.shortcut, "↩")
        XCTAssertEqual(RowButtonKind.jump.shortcut, "↩")
        XCTAssertEqual(RowButtonKind.branch.shortcut, "⌘↩")
        XCTAssertEqual(RowButtonKind.resume.title, "Resume")
        XCTAssertEqual(RowButtonKind.jump.title, "Jump")
        XCTAssertEqual(RowButtonKind.branch.title, "Branch")
    }
}
