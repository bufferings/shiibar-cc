// Key interpretation for the popover and the window (DESIGN.md §4.5 "key
// operations" table, §4.6 text size / hit navigation / ⌘F, §8.49). The app's
// key monitor runs BEFORE the focused view (also when the search field has
// focus), turns the NSEvent into `ListKey` + `ListKeyModifiers`, builds the
// context from `UnifiedListState.keyContext(...)`, and obeys the decision:
//   - `.passThrough`: hand the event on unchanged (normal text editing in
//     the search field, Tab, ⌘C, Space / Page Down scrolling the
//     conversation pane, ...);
//   - `.passToConversationPane`: hand the event on to the conversation
//     pane's web view, making it the first responder first when it is not
//     (Space / ⇧Space / Page Up / Page Down with list focus scroll the
//     conversation);
//   - `.ignore`: swallow the event and do nothing (a key the table assigns
//     but that has no effect in this context — e.g. Esc in the window must
//     not reach the search field, which would clear the query);
//   - `.perform(command)`: swallow and run `UnifiedListState.perform`.
// The table has two columns: "the search field has focus" and "the list has
// focus" (= the search field does not have focus, including the
// conversation pane having focus). The row keys (↑ / ↓, Enter, ⌘Enter)
// act on the list with list focus only: in the search field, Enter runs the
// search and ↑ / ↓ browse the search history. The existing
// `ConversationsKeyCommands` grammar (text size, ⌘G / ⇧⌘G, ⌘F, ⌘R) is folded in
// here.

import Foundation

/// The keys the table assigns. Every other key arrives as `.other`.
public enum ListKey: Equatable, Sendable {
    case upArrow
    case downArrow
    case leftArrow
    case rightArrow
    /// Return and keypad Enter.
    case returnKey
    case escape
    /// Delete (backspace) and forward delete.
    case delete
    /// Tab (with Shift, Shift-Tab).
    case tab
    /// Any other key, with AppKit's `charactersIgnoringModifiers`.
    case other(charactersIgnoringModifiers: String?)
}

/// Device-independent modifiers. The app must NOT map AppKit's `.function`
/// / `.numericPad` flags here: arrow keys always carry them.
public struct ListKeyModifiers: OptionSet, Equatable, Sendable {
    public let rawValue: Int
    public init(rawValue: Int) { self.rawValue = rawValue }

    public static let command = ListKeyModifiers(rawValue: 1 << 0)
    public static let shift = ListKeyModifiers(rawValue: 1 << 1)
    public static let option = ListKeyModifiers(rawValue: 1 << 2)
    public static let control = ListKeyModifiers(rawValue: 1 << 3)
}

/// What the list shows (§4.6 "Archive view"): the normal list (Running,
/// Starred, Recent) or the Archive view. Shared by the popover and the
/// window; never persisted.
public enum ListMode: Equatable, Sendable {
    case normal
    case archive
}

/// Everything the key decision depends on.
public struct ListKeyContext: Equatable, Sendable {
    /// Where the conversation pane sits (§4.5 "pane layout").
    public var layout: PaneLayout
    /// The search field has keyboard focus (false = "the list has focus").
    public var searchFieldFocused: Bool
    /// The list shows at least one row.
    public var hasRows: Bool
    public var hasSelection: Bool
    /// The selected row's primary button (Jump / Resume) is enabled.
    public var primaryEnabled: Bool
    /// The selected row's primary button is the disabled Jump of a row the
    /// app cannot jump to: Enter shows its conversation instead
    /// (`UnifiedListState.selectedRowShowsConversation`).
    public var primaryShowsConversation: Bool
    /// The selected row's Branch is enabled.
    public var branchEnabled: Bool
    /// The conversation pane shows a conversation: a row is selected, and
    /// the bottom pane is not minimized.
    public var conversationPaneVisible: Bool
    /// Keys go to the popover (true) or to the window (false).
    public var isPopover: Bool
    /// An input method has uncommitted (marked) text.
    public var hasMarkedText: Bool
    /// A row drag is in progress (§4.5 "row drag").
    public var cardDragging: Bool
    /// The Archive view is shown (§4.6 "Archive view").
    public var isArchiveView: Bool
    /// The search field has text (the Archive view's search included).
    public var hasSearchText: Bool
    /// A search is active (run with Enter and not ended — §4.6 "search
    /// field"), whatever the field holds now.
    public var isSearchActive: Bool

    public init(
        layout: PaneLayout,
        searchFieldFocused: Bool,
        hasRows: Bool,
        hasSelection: Bool,
        primaryEnabled: Bool,
        primaryShowsConversation: Bool = false,
        branchEnabled: Bool,
        conversationPaneVisible: Bool,
        isPopover: Bool,
        hasMarkedText: Bool,
        cardDragging: Bool = false,
        isArchiveView: Bool = false,
        hasSearchText: Bool = false,
        isSearchActive: Bool = false
    ) {
        self.layout = layout
        self.searchFieldFocused = searchFieldFocused
        self.hasRows = hasRows
        self.hasSelection = hasSelection
        self.primaryEnabled = primaryEnabled
        self.primaryShowsConversation = primaryShowsConversation
        self.branchEnabled = branchEnabled
        self.conversationPaneVisible = conversationPaneVisible
        self.isPopover = isPopover
        self.hasMarkedText = hasMarkedText
        self.cardDragging = cardDragging
        self.isArchiveView = isArchiveView
        self.hasSearchText = hasSearchText
        self.isSearchActive = isSearchActive
    }
}

/// What a consumed key does.
public enum ListKeyCommand: Equatable, Sendable {
    /// ↑ with list focus: previous row.
    case moveUp
    /// ↓ with list focus: next row.
    case moveDown
    /// Enter in the search field: search with the field's text, or end the
    /// search when the text is empty (`SearchSubmission`).
    case submitSearch
    /// ↑ in the search field: the previous (older) search history entry.
    case olderSearchHistory
    /// ↓ in the search field: the next (newer) search history entry, or
    /// the text typed before the history was browsed.
    case newerSearchHistory
    /// ⌘↑ with list focus in the bottom layout: the bottom pane one step up
    /// (§4.5 "bottom pane").
    case paneStepUp
    /// ⌘↓ with list focus in the bottom layout: one step down.
    case paneStepDown
    /// Enter with list focus and no selection: the first row is selected
    /// (§4.5 "key operations", §8.66).
    case selectFirstRow
    /// Enter with list focus: the selected row's primary button (Jump /
    /// Resume).
    case primary
    /// Enter with list focus on a row whose primary button is the disabled
    /// Jump of a row the app cannot jump to: show its conversation (§4.5
    /// "key operations").
    case showConversation
    /// ⌘Enter with list focus: the selected row's Branch.
    case branch
    /// ⌘G: next hit in the conversation.
    case nextMatch
    /// ⇧⌘G: previous hit.
    case previousMatch
    /// ⌘F with list focus: focus the search field.
    case focusSearch
    /// Tab in the search field: focus the list, with or without a
    /// selection; the selection does not change (§4.5 "key operations").
    case focusList
    /// ⌘R: Refresh (§4.6), with either focus.
    case refresh
    /// Esc in the popover with no selection.
    case closePopover
    /// Esc with a selection: deselect (§4.5 "key operations").
    case deselect
    /// Esc in the search field while it has text or a search is active:
    /// clear the text and end the search; focus stays in the search field.
    case clearSearchText
    case increaseTextSize
    case decreaseTextSize
    case resetTextSize
    /// Esc during a row drag: cancel the drag only (§4.5 "row drag").
    case cancelCardDrag
    /// Esc while the Archive view is shown: back to the normal list only
    /// (the popover stays open — §4.5 "key operations").
    case leaveArchiveView
}

public enum ListKeyDecision: Equatable, Sendable {
    case passThrough
    /// Hand the event on to the conversation pane's web view (made the first
    /// responder first when it is not), which scrolls the conversation with
    /// the key (its standard behavior).
    case passToConversationPane
    case ignore
    case perform(ListKeyCommand)
}

public enum UnifiedListKeys {
    /// Decide what a key event does (§4.5 table). Rules:
    /// - marked text: every key goes to the input method (Enter commits,
    ///   ↑ / ↓ pick candidates);
    /// - ↑ / ↓ without modifiers: in the search field, the search history
    ///   (older / newer); with list focus, the row step. Always consumed
    ///   (moving at an edge, with no rows or with no history does nothing);
    /// - ⌘↑ / ⌘↓: text editing in the search field; with list focus, the
    ///   bottom pane one step up / down in the bottom layout (at an end,
    ///   nothing), consumed with no effect in the right layout;
    /// - Enter in the search field: run the search with the field's text
    ///   (focus stays in the field);
    /// - Enter with list focus: with no selection, select the first
    ///   row (no rows: consumed with no effect); the primary button when a
    ///   row is selected and the button is enabled; on a row the app cannot
    ///   jump to (its primary is the disabled Jump), show its conversation;
    ///   otherwise consumed with no effect;
    /// - ⌘Enter: consumed with no effect in the search field; with list
    ///   focus, Branch when a row is selected and Branch is enabled,
    ///   otherwise consumed with no effect;
    /// - → / ← without modifiers: text editing in the search field;
    ///   consumed with no effect with list focus;
    /// - Space / ⇧Space / Page Up / Page Down: with list focus while the
    ///   conversation pane shows a conversation, handed to the pane, which
    ///   scrolls it; otherwise as below;
    /// - a character or Delete: not assigned in either focus state — text
    ///   editing in the search field; with list focus the focused view gets
    ///   it unchanged (see `isTyping` for the app's no-beep guard);
    /// - Esc, the first that applies: in the search field with text or
    ///   while a search is active, clear the text and end the search; while
    ///   the Archive view is shown, return to the normal
    ///   list only; with a selection, deselect (with either focus);
    ///   otherwise close the popover, consumed with no effect in the window;
    /// - ⌘G / ⇧⌘G: only while the conversation pane is visible (consumed
    ///   otherwise);
    /// - Tab without modifiers in the search field: focus the list (the
    ///   window's key view loop has no other stop while no conversation is
    ///   shown, so the standard traversal would leave focus in the field);
    ///   with list focus, and Shift-Tab, the standard focus traversal;
    /// - ⌘F: with list focus only (consumed with no effect in the search
    ///   field); ⌘R / ⌘+ / ⌘− / ⌘0: always;
    /// - any other key or modifier combination passes through;
    /// - during a row drag: Esc cancels the drag only (the popover stays
    ///   open), and every other key of the table is consumed with no effect
    ///   (§4.5 "row drag": cancel).
    public static func decide(key: ListKey, modifiers: ListKeyModifiers, context: ListKeyContext) -> ListKeyDecision {
        if context.cardDragging {
            if key == .escape && modifiers.isEmpty { return .perform(.cancelCardDrag) }
            return isTableKey(key: key, modifiers: modifiers) ? .ignore : .passThrough
        }
        if context.hasMarkedText {
            return .passThrough
        }
        let inSearchField = context.searchFieldFocused
        switch key {
        case .upArrow, .downArrow:
            if modifiers == [.command] {
                if inSearchField { return .passThrough }
                guard context.layout == .bottom else { return .ignore }
                return .perform(key == .upArrow ? .paneStepUp : .paneStepDown)
            }
            guard modifiers.isEmpty else { return .passThrough }
            if inSearchField {
                return .perform(key == .upArrow ? .olderSearchHistory : .newerSearchHistory)
            }
            return .perform(key == .upArrow ? .moveUp : .moveDown)
        case .returnKey:
            if inSearchField {
                if modifiers.isEmpty { return .perform(.submitSearch) }
                return modifiers == [.command] ? .ignore : .passThrough
            }
            if modifiers.isEmpty {
                if !context.hasSelection {
                    return context.hasRows ? .perform(.selectFirstRow) : .ignore
                }
                if context.primaryShowsConversation {
                    return .perform(.showConversation)
                }
                return (context.hasSelection && context.primaryEnabled) ? .perform(.primary) : .ignore
            }
            if modifiers == [.command] {
                return (context.hasSelection && context.branchEnabled) ? .perform(.branch) : .ignore
            }
            return .passThrough
        case .rightArrow, .leftArrow:
            guard modifiers.isEmpty, !inSearchField else { return .passThrough }
            return .ignore
        case .delete:
            return .passThrough
        case .tab:
            return (inSearchField && modifiers.isEmpty) ? .perform(.focusList) : .passThrough
        case .escape:
            guard modifiers.isEmpty else { return .passThrough }
            if inSearchField && (context.hasSearchText || context.isSearchActive) {
                return .perform(.clearSearchText)
            }
            if context.isArchiveView { return .perform(.leaveArchiveView) }
            if context.hasSelection { return .perform(.deselect) }
            return context.isPopover ? .perform(.closePopover) : .ignore
        case .other(let characters):
            if isConversationScrollKey(characters: characters, modifiers: modifiers) {
                if !inSearchField && context.conversationPaneVisible { return .passToConversationPane }
                return .passThrough
            }
            if let command = ConversationsKeyCommands.command(
                charactersIgnoringModifiers: characters,
                hasCommand: modifiers.contains(.command),
                hasShift: modifiers.contains(.shift),
                hasOtherModifiers: modifiers.contains(.option) || modifiers.contains(.control)
            ) {
                switch command {
                case .increaseTextSize: return .perform(.increaseTextSize)
                case .decreaseTextSize: return .perform(.decreaseTextSize)
                case .resetTextSize: return .perform(.resetTextSize)
                case .focusSearch: return inSearchField ? .ignore : .perform(.focusSearch)
                case .refresh: return .perform(.refresh)
                case .nextMatch:
                    return context.conversationPaneVisible ? .perform(.nextMatch) : .ignore
                case .previousMatch:
                    return context.conversationPaneVisible ? .perform(.previousMatch) : .ignore
                }
            }
            return .passThrough
        }
    }

    /// AppKit's `charactersIgnoringModifiers` for Page Up and Page Down
    /// (`NSPageUpFunctionKey`, `NSPageDownFunctionKey`).
    static let pageUpCharacters = "\u{F72C}"
    static let pageDownCharacters = "\u{F72D}"

    /// Space and ⇧Space, Page Up and Page Down without other modifiers: the
    /// keys that scroll the conversation pane with list focus (§4.5 "key
    /// operations").
    static func isConversationScrollKey(characters: String?, modifiers: ListKeyModifiers) -> Bool {
        guard let characters else { return false }
        switch characters {
        case " ": return modifiers.isEmpty || modifiers == [.shift]
        case pageUpCharacters, pageDownCharacters: return modifiers.isEmpty
        default: return false
        }
    }

    /// Whether the key is one of the §4.5 "key operations" table's keys
    /// (typing included).
    public static func isTableKey(key: ListKey, modifiers: ListKeyModifiers) -> Bool {
        if isTyping(key: key, modifiers: modifiers) { return true }
        switch key {
        case .upArrow, .downArrow:
            return modifiers.isEmpty || modifiers == [.command]
        case .leftArrow, .rightArrow, .escape:
            return modifiers.isEmpty
        case .returnKey:
            return modifiers.isEmpty || modifiers == [.command]
        case .delete:
            return true
        case .tab:
            return modifiers.isEmpty
        case .other(let characters):
            if isConversationScrollKey(characters: characters, modifiers: modifiers) { return true }
            return ConversationsKeyCommands.command(
                charactersIgnoringModifiers: characters,
                hasCommand: modifiers.contains(.command),
                hasShift: modifiers.contains(.shift),
                hasOtherModifiers: modifiers.contains(.option) || modifiers.contains(.control)
            ) != nil
        }
    }

    /// Whether the key types text (a character or Delete, without Command
    /// or Control — Shift and Option still produce characters). `decide`
    /// passes these through; with list focus the table assigns them nothing
    /// (§4.5), so the app swallows them when no view that takes them has
    /// focus (the window itself would answer with the system beep).
    public static func isTyping(key: ListKey, modifiers: ListKeyModifiers) -> Bool {
        guard !modifiers.contains(.command), !modifiers.contains(.control) else { return false }
        switch key {
        case .delete: return true
        case .other(let characters): return isTextInput(characters)
        default: return false
        }
    }

    /// Whether the key produces text: a non-empty string without control
    /// characters (Tab, ...) and outside AppKit's function-key range
    /// (U+F700–U+F8FF: arrows, F-keys, Home, ...).
    static func isTextInput(_ characters: String?) -> Bool {
        guard let characters, !characters.isEmpty else { return false }
        return characters.unicodeScalars.allSatisfy { scalar in
            let value = scalar.value
            if value < 0x20 || value == 0x7F { return false }
            if (0xF700...0xF8FF).contains(value) { return false }
            return true
        }
    }
}

/// One key hint in the footer or the bottom panel (§4.5 "key hints", §4.6
/// "bottom panel"): a key chip followed by an action name. The hints show
/// the movement keys only; the action keys are shown inside the bottom
/// panel's buttons (`RowButtonKind.shortcut`).
public struct KeyHint: Equatable, Sendable {
    public let key: String
    public let label: String

    public init(key: String, label: String) {
        self.key = key
        self.label = label
    }

    public static let move = KeyHint(key: "\u{2191}\u{2193}", label: "Move")
    /// Enter in the search field runs the search.
    public static let search = KeyHint(key: "\u{21A9}", label: "Search")
    /// ↑ / ↓ in the search field browse the search history.
    public static let history = KeyHint(key: "\u{2191}\u{2193}", label: "History")
    /// Tab in the search field moves the focus to the list.
    public static let list = KeyHint(key: "\u{21E5}", label: "List")
}

public enum KeyHints {
    /// The list's key hints — §4.5 "key hints": the left side of the
    /// bottom layout's bottom panel, and the list column's footer in the
    /// right layout. With list focus: `↑↓ Move`.
    public static let footer: [KeyHint] = [.move]
    /// The same places while the search field has focus: `↩ Search`,
    /// `↑↓ History` and `⇥ List`.
    public static let searchField: [KeyHint] = [.search, .history, .list]

    /// The hints for the focus location.
    public static func hints(searchFieldFocused: Bool) -> [KeyHint] {
        searchFieldFocused ? searchField : footer
    }
}
