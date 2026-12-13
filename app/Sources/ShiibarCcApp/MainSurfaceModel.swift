// The one model behind the popover and the window (DESIGN.md §4.5 "the
// popover and the window share one state", §4.6, §8.49). It holds the single
// `UnifiedListState` (Core), feeds it events (daemon updates, search
// results, clock ticks, user input), executes the effects it returns, and
// runs the daemon request pipelines around it (§4.2): `conversations_index`
// on open, `conversations_search` (Enter in the search field, Refresh, ...), `conversations_show` for
// the conversation pane and its reload (§4.6 "conversation pane reload"),
// the row verbs (`focus` / `open_resume_window`), `seen`, and Refresh (the
// search plus a `reconcile` request — §4.6).
// Both surfaces' views render from this object only; decisions live in Core.
//
// Every outward action is injectable (the daemon requester, the reconcile
// request, UserDefaults, the clock) so tests drive it with spies and never
// touch the real daemon, state dir, or defaults.

import AppKit
import Combine
import ConversationsWebPaneKit
import Foundation
import os
import ShiibarCcCore

private let surfaceLog = Logger(
    subsystem: Bundle.main.bundleIdentifier ?? "cc.shiibar.menubar",
    category: "conversations"
)

/// Which surface shows the shared layout.
enum MainSurface: Equatable {
    case popover
    case window
}

/// One warning row of the fixed footer (§4.5 "making failures visible").
enum SurfaceWarning: Equatable, Hashable {
    case disconnected
    case notificationsDenied
    case automationPermission

    var text: String {
        switch self {
        case .disconnected: return "Disconnected from daemon \u{2014} reconnecting\u{2026}"
        case .notificationsDenied: return "Notifications permission denied"
        case .automationPermission: return "Automation permission needed (run \"shiibar-cc doctor\")"
        }
    }
}

@MainActor
final class MainSurfaceModel: ObservableObject {
    // MARK: - Shared list state

    /// The single state machine (§4.5). Views read `blocks`,
    /// `emptyStateText`, `footerHints`, `paneContent` from here.
    @Published private(set) var list: UnifiedListState

    /// The search field's text (§4.6 "search field"). Typing never
    /// searches: Enter does (`submitSearch`), and the searched query is
    /// `searchedQuery`.
    @Published var query: String = "" {
        didSet {
            guard query != oldValue else { return }
            queryDidChange()
        }
    }

    /// The query of the active search (trimmed, NFC); nil while no search
    /// is active (the browse list). It decides the list, the "Results for"
    /// line and the conversation pane's hits; Refresh runs it again.
    @Published private(set) var searchedQuery: String?

    /// The queries searched with Enter (§4.6), shared by both surfaces and
    /// persisted in `defaults`.
    private(set) var searchHistory: SearchHistory
    /// ↑ / ↓ in the search field.
    private var historyBrowser = SearchHistoryBrowser()
    /// Set while a history entry is written to `query`, so that write does
    /// not end the browsing.
    private var isApplyingHistoryEntry = false

    /// The search field shows the "not yet searched" mark (↩).
    var showsUnsearchedMark: Bool {
        SearchSubmission.showsUnsearchedMark(fieldText: query, searchedQuery: searchedQuery)
    }

    /// The terms the list rows highlight (§4.6 "search scope"): the
    /// searched query's terms; none while no search is active.
    var highlightTerms: [String] {
        ConversationsQuery.validTerms(searchedQuery ?? "")
    }

    /// The line above the list while a search is active; nil hides it.
    var searchResultsLine: SearchResultsLine? {
        SearchResultsLine(searchedQuery: searchedQuery, count: list.visibleRows.count)
    }

    /// The list scroll position (§4.5: shared by the popover and the
    /// window). Written by the visible surface's list as it scrolls and
    /// restored by a surface's list when that surface is shown. Deliberately
    /// not published: a scroll tick must not re-render the surfaces.
    var listScrollAnchor: ListScrollAnchor?
    /// The normal list's scroll position, kept while the Archive view is
    /// shown (§4.6 "Archive view": back on the normal list, it returns
    /// there).
    private var normalListScrollAnchor: ListScrollAnchor?
    /// Scroll the list to its top (the Archive view was shown).
    @Published private(set) var scrollToTopRequest = 0
    /// Scroll the list back to `listScrollAnchor` (the normal list is back).
    @Published private(set) var scrollRestoreRequest = 0
    /// Set from a switch to or from the Archive view until the visible
    /// surface's list has scrolled for it: until then the list records no
    /// scroll position, so the one just set is not replaced by the other
    /// view's offset.
    private(set) var isListScrollRestorePending = false

    /// The visible surface's list carried out the scroll the switch asked
    /// for.
    func listScrollRestoreDone() { isListScrollRestorePending = false }

    // MARK: - Fixed footer

    @Published private(set) var warnings: [SurfaceWarning] = []
    @Published private(set) var indexProgress: IndexProgress?
    @Published private(set) var messageError: MessageLineError?
    @Published private(set) var transient: MessageTransient?

    struct IndexProgress: Equatable {
        let done: Int
        let total: Int
    }

    /// The message line (§4.6 priority), nil = the line is hidden.
    var messageText: String? {
        MessageLine.text(
            indexProgress: indexProgress.map { (done: $0.done, total: $0.total) },
            error: messageError,
            transient: transient
        )
    }

    // MARK: - Refresh: the header row's Refresh button and ⌘R (§4.5 / §4.6)

    /// From the start of a Refresh until both its search and its reconcile
    /// have finished. The header row's Refresh button is disabled and turns
    /// meanwhile (`RefreshButtonState`).
    @Published private(set) var isRefreshing = false

    // MARK: - Conversation pane

    /// The message page (§4.6 rendering engine). One instance; whichever
    /// surface is visible hosts its web view. Created on first use: the
    /// model is constructed during `AppDelegate.init`, before NSApplication
    /// exists, where no web view may be built.
    private(set) lazy var webPane: WebPaneController = makeWebPane()
    private var webPaneCreated = false
    private let webPaneFactory: @MainActor () -> WebPaneController
    /// One-line error for the message surface (§4.6: not in the index, or
    /// a failed `conversations_show`).
    @Published private(set) var paneLoadError: String?
    /// The message surface shows `No conversation to show`: not in the index
    /// for a Running row's conversation (§4.6 "conversation pane"). A new
    /// selection of the row and the reload triggers run show again.
    @Published private(set) var paneShowsNoConversation = false
    /// The end marker's elapsed text last handed to the page (nil = none).
    private(set) var paneElapsedText: String?
    /// How the page was last told to show the conversation: a first load,
    /// or a reload's update with Core's comparison of the message lists.
    private(set) var lastPaneRender: PaneRender?

    enum PaneRender: Equatable {
        case load
        case update(ConversationPaneUpdate)
    }
    /// All in-body hits of the current query, document order (§4.6).
    @Published private(set) var hits: [ConversationHit] = []
    @Published private(set) var currentHitIndex: Int?

    /// The conversation pane's match row (§4.6 "hit navigation"): nil
    /// while no search is active; while one is, `Match N of M` (N counted
    /// from the oldest hit as 1), `No matches in the messages`, or empty
    /// while there are no messages to count in.
    var matchRow: ConversationMatchRow? {
        let pane: ConversationMatchRow.Pane
        switch list.paneContent {
        case .hidden:
            return nil
        case .noSelection:
            pane = .noSelection
        case .conversation(let shown):
            if !shown.showsMessages || paneShowsNoConversation {
                pane = .noConversationToShow
            } else if paneLoadError != nil {
                pane = .loadError
            } else if detail == nil {
                pane = .loading
            } else {
                pane = .messages
            }
        }
        return ConversationMatchRow.state(
            isSearching: searchedQuery != nil, pane: pane, hitCount: hits.count, currentHitIndex: currentHitIndex)
    }

    // MARK: - Requests to the views (tokens: a change = act once)

    /// Focus the search field with the caret at the end (§4.5 popover open,
    /// ⌘F) — per surface, so a request meant for one surface never fires
    /// later on the other surface's field. (Moving focus to the list is an
    /// immediate AppKit action: `onFocusList`.)
    @Published private(set) var searchFocusRequests: [MainSurface: Int] = [:]
    /// Scroll the list by the minimum amount that shows the selected row.
    @Published private(set) var scrollSelectionRequest = 0
    /// Move keyboard focus to the conversation pane (a row the app cannot
    /// jump to shows its conversation — §4.5) — per surface.
    @Published private(set) var paneFocusRequests: [MainSurface: Int] = [:]
    /// Re-attach the shared web view to the visible surface's pane host.
    @Published private(set) var paneAttachRequest = 0

    /// The row whose more-button menu is open (§4.6 "Archive": its box gets
    /// a pale gray ground meanwhile); nil while none is.
    @Published private(set) var openRowMenuKey: UnifiedRowKey?
    /// The more button that was clicked last: where its menu opens.
    private weak var pendingMoreButtonAnchor: NSView?

    // MARK: - Surfaces

    /// The surface on screen (the popover and the window are never shown at
    /// the same time — §4.5 "tray icon click").
    @Published private(set) var visibleSurface: MainSurface?
    /// The window's layout (§4.5 "pane layout"), persisted. Changed only by
    /// the header row's two icons; the popover is always `.bottom`.
    @Published private(set) var windowLayout: PaneLayout
    /// The bottom pane's height at the normal step, as a fraction of the
    /// area between the header row and the bottom panel (§4.5 "bottom
    /// pane"), persisted. Shared by the popover and the window.
    @Published private(set) var bottomPaneFraction: Double
    /// Window pin (§4.5 "pin (Keep on Top)"), persisted.
    @Published private(set) var keepOnTop: Bool
    /// The window is in macOS full screen (reported by the controller from
    /// the window's full-screen transitions; false while the window is
    /// closed). The popover is never full screen: read it through
    /// `isFullScreen(_:)`.
    @Published private(set) var windowFullScreen = false
    /// The height of a title bar the system keeps over the full-screen
    /// window's content (`WindowFullScreenInset`); always 0 outside full
    /// screen, where the layout draws under the title bar on purpose.
    @Published private(set) var windowFullScreenTopInset: Double = 0
    /// The surface form (§4.5 "surface form"), persisted. Changed only by
    /// `Open in window` and `Open in popover`.
    @Published private(set) var surfaceForm: SurfaceForm

    // MARK: - Callbacks into the AppKit layer (set by `MainSurfaceController`)

    var onClosePopover: () -> Void = {}
    var onOpenInWindow: () -> Void = {}
    /// `Open in popover`, in its order (§4.5 "header row"): close the
    /// window, then (the model saves the form) show the popover.
    var onCloseWindowForPopover: () -> Void = {}
    var onShowPopoverFromWindow: () -> Void = {}
    var onPresentMenu: (_ anchor: NSView, _ surface: MainSurface) -> Void = { _, _ in }
    /// Open a row's more-button menu with these items at `anchor` (§4.6
    /// "Archive"); `completion` receives the chosen item's command, or nil
    /// when the menu closes without a choice.
    var onPresentRowMenu: (
        _ items: [RowMenuItem], _ anchor: NSView, _ surface: MainSurface,
        _ completion: @escaping @MainActor (RowMenuCommand?) -> Void
    ) -> Void = { _, _, _, completion in completion(nil) }
    var onKeepOnTopChanged: (Bool) -> Void = { _ in }
    /// The window's layout changed (the controller applies the layout's
    /// minimum width and widens a narrower window — §4.5 "pane layout").
    var onWindowLayoutChanged: (PaneLayout) -> Void = { _ in }
    /// Move keyboard focus to the list on this surface: the search field
    /// resigns first responder, so its caret disappears (§4.5 "key
    /// operations").
    var onFocusList: (MainSurface) -> Void = { _ in }
    /// Make this surface's window key without moving the keyboard focus (a
    /// click on a heading — §4.5 "collapsing sections").
    var onMakeSurfaceKey: (MainSurface) -> Void = { _ in }
    /// Called every time a surface is shown (AppState: re-evaluate the
    /// notification permission — §4.5).
    var onSurfaceShown: () -> Void = {}

    // MARK: - Injected dependencies

    /// Sends the conversation requests, the row verbs and `seen` (§4.2).
    let requester: DaemonRequesting
    /// Send `{"cmd":"reconcile"}` to the daemon for Refresh (§4.5 "running
    /// reconcile") and hand the outcome to the completion on the main
    /// actor. Set by AppState; until then (and in tests that do not set a
    /// spy) the request never completes, like an unanswered one.
    var requestReconcile: (_ completion: @escaping @MainActor (ReconcileRequestOutcome) -> Void) -> Void = { _ in }
    /// The reconcile status Refresh's request was answered with: one more
    /// observation of the daemon's latest status, as from the subscribe
    /// stream (AppState: the warning row — §4.5).
    var onReconcileStatus: (ReconcileStatus) -> Void = { _ in }
    /// The `terminal` of Resume / Branch: the Settings `Terminal` value
    /// (§4.6 "Resume and Branch"); the agent list plays no part.
    var resumeTerminal: () -> String
    /// A row verb was denied the Automation permission (§4.5: the TCC
    /// warning row, shown until the app quits). Refresh's denial reaches
    /// the row through `onReconcileStatus` instead.
    var onPermissionDenied: () -> Void = {}
    private let defaults: UserDefaults
    private let clock: () -> Date
    /// Run an action on the main actor after a delay (the second History
    /// refetch after a Running row ended, and the end of a finished
    /// Refresh's transient — §4.6 / §9). Injected for tests.
    private let schedule: (_ seconds: Double, _ action: @escaping @MainActor () -> Void) -> Void
    /// The mark-read timer (§4.5 "operations that lower the unreviewed
    /// flag"): runs the action after the §9 time. Separate from `schedule`
    /// so tests fire it on their own. Injected for tests.
    private let markReadSchedule: (_ seconds: Double, _ action: @escaping @MainActor () -> Void) -> Void
    /// The `seen` requests in flight, for the resend after a `rekey`.
    private var seenRequests = SeenRequestTracker()
    /// The text size of both surfaces (DESIGN.md §4.5 "text size"); the
    /// roots observe it for the scale and the widths.
    let textSize: TextSizeStore
    /// The window's right-layout list column width (DESIGN.md §4.5 "column
    /// boundary drag"), persisted in the same defaults as the rest.
    let listColumnWidth: ListColumnWidthStore

    // MARK: - Private pipeline state

    /// The shown conversation; nil while it loads (and with no pane).
    /// Published: the match row tells loading from loaded by it.
    @Published private var detail: ConversationDetail?
    private var renderedMessages: [RenderedMessage] = []
    /// Per-conversation scroll memory (message granularity, §4.6), kept
    /// until the app quits (§4.5).
    private var scrollMemory: [String: Int64] = [:]
    private var searchRequest: DaemonRequestHandle?
    private var showRequest: DaemonRequestHandle?
    private var indexRequest: DaemonRequestHandle?
    /// The index on open delivered its `done` line (§4.2): the build
    /// succeeded.
    private var indexSucceeded = false
    /// The conversation pane's own `conversations_index` (§4.6
    /// "conversation pane reload": a separate request from the index on
    /// open; neither cancels the other).
    private var paneIndexRequest: DaemonRequestHandle?
    private var searchGeneration = 0
    private var indexGeneration = 0
    private var transientGeneration = 0
    private var delayedRefetchGeneration = 0
    /// The current Refresh's search result (true = success); nil until it
    /// lands.
    private var refreshSearchSucceeded: Bool?
    /// The current Refresh's reconcile result; nil until it lands.
    private var refreshReconcile: ReconcileRequestOutcome?
    private var refreshGeneration = 0

    /// One load of the conversation pane in flight (§4.6 "conversation
    /// pane" / "conversation pane reload"): the first load of a
    /// conversation, or a reload.
    private struct PaneLoad {
        enum Trigger: Equatable {
            case firstLoad
            /// Trigger 1 (index, then show).
            case statusChange
            /// The reload after trigger 1 (index, then show).
            case followUp
            /// The one rerun of triggers that arrived during a load (index,
            /// then show, whatever the triggers were).
            case rerun
            /// Trigger 2: the search of the open / key catch-up, then show.
            case surfaceShown
            /// Trigger 3: Refresh's search, then show.
            case refresh
        }

        enum Phase: Equatable {
            case indexing
            case awaitingSearch
            case showing
        }

        let sessionID: String
        let trigger: Trigger
        var phase: Phase
        /// Schedule the follow-up reload when this load completes (§4.6:
        /// after a status-change reload only, never after the follow-up).
        let schedulesFollowUp: Bool
    }

    private var paneLoad: PaneLoad?
    /// Matches request completions to the pane load that started them; a
    /// newer load (a switched conversation included) drops older results.
    private var paneLoadGeneration = 0
    /// A reload trigger arrived while a pane load was in flight: one rerun
    /// (index, then show) follows its completion (§4.6).
    private var paneReloadPending = false
    /// One of the pending triggers was a status change: the rerun schedules
    /// the follow-up reload.
    private var paneReloadPendingFollowUp = false
    private var paneFollowUpGeneration = 0
    private var clockTimer: Timer?
    private var subscriptions: Set<AnyCancellable> = []

    init(
        home: String?,
        defaults: UserDefaults,
        textSize: TextSizeStore,
        requester: DaemonRequesting,
        resumeTerminal: @escaping () -> String = { ResumeTerminal.iterm2.requestValue },
        clock: @escaping () -> Date = Date.init,
        schedule: @escaping (_ seconds: Double, _ action: @escaping @MainActor () -> Void) -> Void = MainSurfaceModel.scheduleOnMain,
        markReadSchedule: @escaping (_ seconds: Double, _ action: @escaping @MainActor () -> Void) -> Void = MainSurfaceModel.scheduleOnMain,
        webPaneFactory: @escaping @MainActor () -> WebPaneController = { WebPaneController() }
    ) {
        self.defaults = defaults
        self.textSize = textSize
        self.listColumnWidth = ListColumnWidthStore(defaults: defaults)
        self.requester = requester
        self.resumeTerminal = resumeTerminal
        self.clock = clock
        self.schedule = schedule
        self.markReadSchedule = markReadSchedule
        self.webPaneFactory = webPaneFactory
        self.searchHistory = SearchHistory.load(from: defaults)
        let now = Int64(clock().timeIntervalSince1970)
        self.list = UnifiedListState(
            home: home, now: now,
            collapsedSections: CollapsedSections.load(from: defaults),
            paneSize: PaneSize.fromStored(defaults.object(forKey: MainSurfaceDefaultsKeys.bottomPaneSize)))
        self.windowLayout = PaneLayout.fromStored(defaults.object(forKey: MainSurfaceDefaultsKeys.paneLayout))
        self.bottomPaneFraction = BottomPane.fractionFromStored(
            defaults.object(forKey: MainSurfaceDefaultsKeys.bottomPaneFraction)) ?? BottomPane.defaultFraction
        // A missing key reads as false == `WindowKeepOnTop.defaultEnabled`.
        self.keepOnTop = defaults.object(forKey: MainSurfaceDefaultsKeys.windowKeepOnTop) as? Bool
            ?? WindowKeepOnTop.defaultEnabled
        self.surfaceForm = SurfaceForm.fromStored(defaults.object(forKey: MainSurfaceDefaultsKeys.surfaceForm))
        textSize.$size
            .removeDuplicates()
            .dropFirst()
            .sink { [weak self] size in
                // The list column's width follows the text size in
                // `PaneSplitView`; the layout does not.
                guard let self else { return }
                if self.webPaneCreated {
                    self.webPane.setTextSize(Double(size.points))
                }
            }
            .store(in: &subscriptions)
    }

    /// Production `schedule`: the main queue after `seconds`.
    nonisolated static func scheduleOnMain(_ seconds: Double, _ action: @escaping @MainActor () -> Void) {
        DispatchQueue.main.asyncAfter(deadline: .now() + seconds) {
            MainActor.assumeIsolated { action() }
        }
    }

    private func makeWebPane() -> WebPaneController {
        let pane = webPaneFactory()
        webPaneCreated = true
        pane.onAnchor = { [weak self] seq in
            guard let self, let sessionID = self.list.selection?.sessionID, !sessionID.isEmpty else { return }
            self.scrollMemory[sessionID] = seq
        }
        pane.setTextSize(Double(textSize.size.points))
        return pane
    }

    deinit {
        clockTimer?.invalidate()
    }

    // MARK: - Inputs from AppState

    /// The daemon's agent table changed (§4.5 Running rows). A status
    /// change of the Running row the pane shows reloads the pane while a
    /// surface is on screen (§4.6 "conversation pane reload", trigger 1).
    func agentsUpdated(_ agents: [Agent]) {
        let before = list
        send(.agentsUpdated(agents))
        if visibleSurface != nil,
           let sessionID = ConversationPaneReload.statusChangeTrigger(before: before, after: list),
           sessionID == paneSessionID {
            requestPaneReload(.statusChange)
        }
    }

    /// Whether the terminal chosen in Settings can be used was decided
    /// again: while it cannot, Resume and Branch are disabled with the
    /// reason as the tooltip (§4.6 "Resume and Branch").
    func resumeTerminalAvailabilityChanged(_ availability: ResumeTerminalAvailability) {
        guard availability != list.resumeTerminalAvailability else { return }
        send(.resumeTerminalAvailabilityChanged(availability))
    }

    func setWarnings(_ warnings: [SurfaceWarning]) {
        if warnings != self.warnings { self.warnings = warnings }
    }

    // MARK: - Surfaces

    /// A surface appeared (popover shown / window opened): re-take the
    /// elapsed base and run it every minute while visible, re-evaluate the
    /// notification permission, and run index -> search (§4.5 "updates
    /// while visible", §4.6 "when the popover or the window opens").
    func surfaceDidShow(_ surface: MainSurface) {
        // A direct switch (`Open in window`, when the popover's close report
        // arrives after the window is shown): the old surface counts as
        // hidden first, so the per-press state ends as on any close (§4.5 "row
        // double-click"). Its own close report, which can arrive after
        // this, is then a no-op.
        if let previous = visibleSurface, previous != surface {
            surfaceDidHide(previous)
        }
        KeyStateDebugLog.log(
            "model surfaceDidShow(\(surface)): previous=\(String(describing: visibleSurface)) isSurfaceKey=\(list.isSurfaceKey)")
        visibleSurface = surface
        send(.layoutChanged(layout(of: surface)))
        send(.clockTicked(now: nowSeconds()))
        startClockTimer()
        paneAttachRequest += 1
        onSurfaceShown()
        // The reload waits for the search this open runs: registered first,
        // so a search that completes at once still counts for it.
        requestSurfaceShownReload()
        runIndexThenSearch()
    }

    /// The window became key (§4.6: index then search when the window
    /// becomes key). The first key after opening counts as the open.
    func windowDidBecomeKey() {
        if visibleSurface != .window {
            surfaceDidShow(.window)
        } else {
            requestSurfaceShownReload()
            runIndexThenSearch()
        }
    }

    /// Trigger 2 (§4.6 "conversation pane reload"): showing a surface (or
    /// the window becoming key) reloads a Running row's conversation.
    private func requestSurfaceShownReload() {
        if case .running = list.selection?.key, paneSessionID != nil {
            requestPaneReload(.surfaceShown)
        }
    }

    func surfaceDidHide(_ surface: MainSurface) {
        // A boundary drag cannot outlive the window: closing it while the
        // mouse is held ends the drag without remembering the width.
        if surface == .window {
            listColumnWidth.cancelDrag()
            // A window closed while in full screen reports no exit; the
            // controller reads the state again when it reopens.
            windowFullScreenChanged(false)
        }
        KeyStateDebugLog.log(
            "model surfaceDidHide(\(surface)): visibleSurface=\(String(describing: visibleSurface)) isSurfaceKey=\(list.isSurfaceKey)")
        guard visibleSurface == surface else { return }
        visibleSurface = nil
        // §4.6: no follow-up reload while neither surface is shown.
        cancelPaneFollowUp()
        send(.surfaceHidden)
        clockTimer?.invalidate()
        clockTimer = nil
    }

    /// The layout `surface` shows (§4.5 "pane layout"): the popover is
    /// always `.bottom`.
    func layout(of surface: MainSurface) -> PaneLayout {
        surface == .popover ? .bottom : windowLayout
    }

    /// One of the window header row's two layout icons (§4.5 "pane
    /// layout"): the window shows the conversation pane there from now on
    /// (saved at once). Picking the right layout while the bottom pane is
    /// minimized opens the pane to the normal step, so the conversation
    /// shows again when the window goes back to the bottom layout.
    func layoutClicked(_ layout: PaneLayout) {
        guard layout != windowLayout else { return }
        withPaneChange(.layoutSwitch) { applyWindowLayout(layout) }
    }

    private func applyWindowLayout(_ layout: PaneLayout) {
        windowLayout = layout
        defaults.set(layout.rawValue, forKey: MainSurfaceDefaultsKeys.paneLayout)
        if layout == .bottom {
            // §4.5: a boundary drag ends without being remembered when the
            // window leaves the right layout.
            listColumnWidth.cancelDrag()
        } else if list.paneSize == .minimized {
            send(.paneSizeChanged(.normal))
        }
        if visibleSurface == .window {
            send(.layoutChanged(layout))
        }
        onWindowLayoutChanged(layout)
    }

    // MARK: - Bottom pane (§4.5 "bottom pane")

    /// A segment of the title row's step control: that step (the normal
    /// step at the remembered height). The current step's segment does
    /// nothing.
    func paneStepClicked(_ size: PaneSize) {
        guard size != list.paneSize else { return }
        withPaneChange(.stepButton) { send(.paneSizeChanged(size)) }
    }

    /// A double click on the title row: maximized <-> the normal step.
    func paneTitleDoubleClicked() {
        withPaneChange(.titleDoubleClick) {
            send(.paneSizeChanged(list.paneSize == .maximized ? .normal : .maximized))
        }
    }

    /// The band was pressed (true) or the press ended or was cancelled
    /// (false): a minimized pane shows its content while pressed.
    func paneBandPressChanged(_ pressed: Bool) {
        send(.paneBandPressChanged(pressed))
    }

    /// A click on the minimized band: the pane opens at the remembered
    /// height.
    func paneBandClicked() {
        guard list.paneSize == .minimized else { return }
        withPaneChange(.bandClick) { send(.paneSizeChanged(.normal)) }
    }

    /// A double click on the band: the normal step at the default height.
    func paneBandDoubleClicked() {
        withPaneChange(.bandDoubleClick) {
            setBottomPaneFraction(BottomPane.defaultFraction)
            send(.paneSizeChanged(.normal))
        }
    }

    /// A band drag ended at `height` (the pane block's height) in an area
    /// `area` tall, with `minimumHeight` for the band and the title row:
    /// the step and the height it leaves (`BottomPane.release`).
    func paneBandReleased(height: Double, area: Double, minimumHeight: Double) {
        let result = BottomPane.release(height: height, area: area, minimumHeight: minimumHeight)
        withPaneChange(.bandRelease) {
            if let fraction = result.fraction {
                setBottomPaneFraction(fraction)
            }
            send(.paneSizeChanged(result.size))
        }
    }

    private func setBottomPaneFraction(_ fraction: Double) {
        guard fraction != bottomPaneFraction else { return }
        bottomPaneFraction = fraction
        defaults.set(fraction, forKey: MainSurfaceDefaultsKeys.bottomPaneFraction)
    }

    var isSpinnerActive: Bool { visibleSurface != nil }

    // MARK: - User input

    func rowClicked(_ key: UnifiedRowKey) { send(.rowClicked(key)) }
    /// A click on the list's empty space (§4.5 "deselecting").
    func listBackgroundClicked() { send(.listBackgroundClicked) }
    func starClicked(sessionID: String) { send(.starToggled(sessionID: sessionID)) }

    /// A click on a heading (§4.5 "collapsing sections"; Core decides
    /// whether it toggles).
    func headingClicked(_ heading: ListHeading) { send(.headingClicked(heading)) }

    /// A click on a row's more button (§4.6 "Archive"); `anchor` is the
    /// button's view, where the menu opens. Core decides whether it opens.
    func moreButtonClicked(_ key: UnifiedRowKey, anchor: NSView?) {
        pendingMoreButtonAnchor = anchor
        send(.moreButtonClicked(key))
    }

    /// The ⌄ menu's `Archived` (§4.5 "⌄ menu").
    func archivedMenuItemChosen() { send(.archivedMenuItemChosen) }

    /// A click on the Archive view's band (§4.6 "Archive view").
    func archiveHeadingClicked() { send(.archiveHeadingClicked) }

    // MARK: - Row drag (§4.5 "row drag")

    /// The button went down on a row; `x` / `y` are window coordinates.
    func rowPressed(_ key: UnifiedRowKey, clickCount: Int, onStar: Bool, x: Double, y: Double) {
        send(.rowPressed(key, clickCount: clickCount, onStar: onStar, x: x, y: y))
    }

    /// The pointer moved with the button held after `rowPressed` (window
    /// coordinates). Core decides once whether the press becomes a drag or
    /// shows why the row cannot be dragged.
    func rowPressDragged(x: Double, y: Double) { send(.rowPressDragged(x: x, y: y)) }

    func rowPressReleased() { send(.rowPressReleased) }

    /// The drag's pointer is at `hit`. Sent only when it changes: every
    /// event re-publishes the state.
    func cardDragMoved(_ hit: ListPointerHit) {
        guard list.cardDrag != nil, list.cardDrag?.lastHit != hit else { return }
        send(.cardDragMoved(hit))
    }

    func cardDragEnded() { send(.cardDragEnded) }

    func cardDragCancelled() {
        guard list.cardDrag != nil else { return }
        send(.cardDragCancelled)
    }
    /// A bottom-panel button (acts on the selected row — §4.5 "action
    /// buttons").
    func buttonClicked(_ button: RowButton) {
        guard let invocation = button.invocation else { return }
        run([.invoke(invocation)])
    }

    /// `Open in window` (§4.5 "header row"): the form becomes the window
    /// form (saved at once), then the popover closes and the window opens.
    func openInWindowClicked() {
        setSurfaceForm(.window)
        onOpenInWindow()
    }

    /// `Open in popover` (§4.5 "header row"): the window closes, the form
    /// becomes the popover form (saved at once), and the popover opens.
    func openInPopoverClicked() {
        onCloseWindowForPopover()
        setSurfaceForm(.popover)
        onShowPopoverFromWindow()
    }

    private func setSurfaceForm(_ form: SurfaceForm) {
        surfaceForm = form
        defaults.set(form.rawValue, forKey: MainSurfaceDefaultsKeys.surfaceForm)
    }

    func menuClicked(anchor: NSView, surface: MainSurface) { onPresentMenu(anchor, surface) }

    /// Whether `surface` is in full screen: only the window can be.
    func isFullScreen(_ surface: MainSurface) -> Bool {
        surface == .window && windowFullScreen
    }

    /// The space `surface` leaves at its top for a title bar kept on
    /// screen in full screen (0 for the popover and outside full screen).
    func topInset(for surface: MainSurface) -> Double {
        surface == .window ? windowFullScreenTopInset : 0
    }

    /// The window entered or left full screen. Leaving it also drops the
    /// top inset.
    func windowFullScreenChanged(_ fullScreen: Bool) {
        if windowFullScreen != fullScreen { windowFullScreen = fullScreen }
        if !fullScreen { windowTopInsetChanged(0) }
    }

    /// The title bar height over the full-screen window's content
    /// (`WindowFullScreenInset.topInset`); ignored outside full screen.
    func windowTopInsetChanged(_ inset: Double) {
        let value = windowFullScreen ? max(0, inset) : 0
        if windowFullScreenTopInset != value { windowFullScreenTopInset = value }
    }

    func keepOnTopClicked() {
        keepOnTop.toggle()
        defaults.set(keepOnTop, forKey: MainSurfaceDefaultsKeys.windowKeepOnTop)
        onKeepOnTopChanged(keepOnTop)
    }

    /// What the key monitor does with the event it routed here.
    enum KeyRouting: Equatable {
        /// Hand the event on to the focused view unchanged.
        case passThrough
        /// Hand the event on to the conversation pane's web view, making it
        /// the first responder first when it is not (Space and Page Up /
        /// Page Down scroll the conversation with list focus — §4.5).
        case passToConversationPane
        /// Swallow the event (handled, or assigned with no effect here).
        case consumed
    }

    /// A key event routed by the key monitor (§4.5 "key operations").
    /// `searchFieldFocused` is where the focus is at the time of the event.
    func handleKey(
        key: ListKey,
        modifiers: ListKeyModifiers,
        surface: MainSurface,
        hasMarkedText: Bool,
        searchFieldFocused: Bool
    ) -> KeyRouting {
        if list.isSearchFieldFocused != searchFieldFocused {
            send(.searchFieldFocusChanged(searchFieldFocused))
        }
        // A key event reaches the key window only.
        if visibleSurface == surface, !list.isSurfaceKey {
            KeyStateDebugLog.log("MISMATCH model handleKey: a key event reached \(surface) while isSurfaceKey=false; set to true")
            send(.surfaceKeyChanged(true))
        }
        let context = list.keyContext(
            isPopover: surface == .popover, hasMarkedText: hasMarkedText, hasSearchText: !query.isEmpty)
        switch UnifiedListKeys.decide(key: key, modifiers: modifiers, context: context) {
        case .passThrough:
            return .passThrough
        case .passToConversationPane:
            return .passToConversationPane
        case .ignore:
            return .consumed
        case .perform(let command):
            keySurface = surface
            defer { keySurface = nil }
            if command == .paneStepUp || command == .paneStepDown {
                withPaneChange(.stepKey) { runTracked { $0.perform(command) } }
            } else {
                runTracked { $0.perform(command) }
            }
            return .consumed
        }
    }

    /// The search field gained or lost keyboard focus (the AppKit layer
    /// observes the first responder). Reports from a surface that is not on
    /// screen are ignored.
    func searchFieldFocusChanged(surface: MainSurface, focused: Bool) {
        guard visibleSurface == surface, list.isSearchFieldFocused != focused else { return }
        send(.searchFieldFocusChanged(focused))
    }

    /// The surface's window became key or stopped being key (§4.5 "row
    /// selection": the selection is inactive while the surface is not key).
    /// Reports from a surface that is not on screen are ignored.
    func surfaceKeyChanged(surface: MainSurface, isKey: Bool) {
        guard visibleSurface == surface, list.isSurfaceKey != isKey else {
            KeyStateDebugLog.log(
                "model surfaceKeyChanged(\(surface), isKey: \(isKey)) ignored: visibleSurface=\(String(describing: visibleSurface)) isSurfaceKey=\(list.isSurfaceKey)")
            return
        }
        KeyStateDebugLog.log("model surfaceKeyChanged(\(surface), isKey: \(isKey)) applied")
        send(.surfaceKeyChanged(isKey))
    }

    /// The left mouse button went down on the surface, before AppKit
    /// dispatches the click (the AppKit layer's event monitor): the system
    /// click count tells a double-click apart, and ⌘ at the second press
    /// makes a double-click run Branch (§4.5 "row double-click"). Presses on a surface that is not on
    /// screen are ignored.
    func pointerDown(
        surface: MainSurface,
        surfaceWasKey: Bool,
        clickCount: Int = 1,
        pressedAt: TimeInterval? = nil,
        commandKey: Bool = false
    ) {
        guard visibleSurface == surface else { return }
        send(.pointerDown(surfaceKey: surfaceWasKey, clickCount: clickCount, pressedAt: pressedAt,
                          commandKey: commandKey))
    }

    /// Focus requests issued by the AppKit layer when a surface opens
    /// (§4.5: the search field).
    func requestInitialFocus() {
        let surface = visibleSurface ?? .popover
        searchFocusRequests[surface, default: 0] += 1
    }

    /// The global hotkey opened the popover or brought the window forward
    /// (§4.5 "global hotkey"): the list takes focus instead of the search
    /// field (Core decides — `UnifiedListEvent.openedByHotKey`).
    func openedByHotKey() {
        send(.openedByHotKey)
    }

    /// `Open in window` opened the window or `Open in popover` opened the
    /// popover (§4.5 "popover" / "window"): the focus of an ordinary open
    /// (Core decides — `UnifiedListEvent.openedBySurfaceSwitch`).
    func openedBySurfaceSwitch() {
        send(.openedBySurfaceSwitch)
    }

    // MARK: - Unreviewed flag (§4.5 "operations that lower the unreviewed flag")

    /// Send `seen` for the target (the lasting selection, and `Mark all as
    /// read`). When the daemon moves the target to another one while it
    /// runs (`targetRekeyed`), `seen` goes once more to the new target after
    /// it ends, if that entry is unreviewed then. No feedback UI: the
    /// unreviewed dot disappearing via the subscribe stream IS the feedback
    /// (§4.5); a failure is logged by the requester.
    func markRead(target: String) {
        let id = seenRequests.started(target: target)
        requester.send(.seen(target: target)) { [weak self] _ in
            guard let self, let resend = self.seenRequests.finished(id: id, agents: self.list.agents) else { return }
            self.requester.send(.seen(target: resend)) { _ in }
        }
    }

    /// The daemon's lists (the `subscribe` snapshot, `marks_changed` —
    /// §4.2): they replace the shown ones.
    func marksDelivered(_ marks: MarkLists) {
        send(.marksDelivered(starred: marks.starred, archived: marks.archived))
    }

    /// Send a star or archive change the list already shows (§4.2). A
    /// refusal (`{"ok":false}`) or no answer puts the daemon's lists back on
    /// screen.
    private func sendMark(_ change: MarkChange) {
        requester.send(.mark(change)) { [weak self] reply in
            guard let self else { return }
            if case .reply(let line) = reply, AckResponse.isAck(line) { return }
            self.requester.send(.marks, decode: MarksResponse.decode) { [weak self] result in
                guard let self, case .success(let lists) = result else { return }
                self.send(.marksDelivered(starred: lists.starred, archived: lists.archived))
            }
        }
    }

    /// The daemon moved an entry to a new target (an `agent_removed` with
    /// reason `rekey` — §4.5 "desktop notifications"). Call before the
    /// agent table with the new target arrives (`agentsUpdated`): the row,
    /// its selection and the conversation pane carry over.
    func targetRekeyed(from: String, to: String) {
        seenRequests.rekeyed(from: from, to: to)
        send(.targetRekeyed(from: from, to: to))
    }

    /// A notification of a session the app cannot jump to was clicked and
    /// the surface is open (§4.5 "notification click"): Core selects the
    /// Running row and starts the mark-read timer over.
    func notificationClicked(target: String) {
        send(.notificationClicked(target: target, hasSearchText: !query.isEmpty || searchedQuery != nil))
    }

    // MARK: - Refresh

    /// Refresh (§4.6), from the header row's Refresh button and from ⌘R:
    /// re-run the search with the same query (History) and send the daemon
    /// a `reconcile` request (Running), then wait for both. A Refresh while
    /// one is in flight does nothing.
    func refresh() {
        guard !isRefreshing else { return }
        isRefreshing = true
        refreshSearchSucceeded = nil
        refreshReconcile = nil
        refreshGeneration += 1
        let generation = refreshGeneration
        setTransient(.refreshing, autoClear: false)
        // Trigger 3 (§4.6 "conversation pane reload"): whatever row the
        // pane shows, show runs again once this search has landed —
        // registered before the search starts, so a search that completes
        // at once still counts for it.
        requestPaneReload(.refresh)
        performSearch()
        requestReconcile { [weak self] outcome in
            guard let self else { return }
            if case .answered(let status) = outcome {
                self.onReconcileStatus(status)
            }
            guard generation == self.refreshGeneration, self.isRefreshing else { return }
            self.refreshReconcile = outcome
            self.settleRefreshIfFinished()
        }
    }

    // MARK: - Hit navigation (§4.6)

    func navigateToOlderHit() {
        if let target = ConversationsHitNavigation.previous(current: currentHitIndex, count: hits.count) {
            jumpToHit(target)
        }
    }

    func navigateToNewerHit() {
        if let target = ConversationsHitNavigation.next(current: currentHitIndex, count: hits.count) {
            jumpToHit(target)
        }
    }

    // MARK: - Events and effects

    private func send(_ event: UnifiedListEvent) {
        runTracked { $0.handle(event) }
        // `No conversation to show` belongs to a Running row. When a Running
        // row that ended hands its selection to the History row with the
        // same session_id, the shown conversation stays the same (no load
        // effect), so the pane loads it again.
        if paneShowsNoConversation, list.isConversationPaneVisible, let selection = list.selection,
           case .conversation = selection.key, !selection.sessionID.isEmpty {
            loadConversation(selection.sessionID)
        }
    }

    /// Apply one change to the list state and run its effects. When the
    /// change started (or started over) the mark-read timer, schedule its
    /// answer after the §9 time (§4.5 "operations that lower the unreviewed
    /// flag"); a cancelled or replaced timer ignores the answer.
    private func runTracked(_ change: (inout UnifiedListState) -> [UnifiedListEffect]) {
        let timerBefore = list.markReadTimerID
        let effects = change(&list)
        if let id = list.markReadTimerID, id != timerBefore {
            markReadSchedule(SelectionMarkRead.delaySeconds) { [weak self] in
                self?.send(.markReadDue(id: id))
            }
        }
        run(effects)
    }

    /// The surface whose key event is being handled (focus effects go
    /// there); otherwise the visible surface.
    private var keySurface: MainSurface?

    private var focusSurface: MainSurface? { keySurface ?? visibleSurface }

    private func run(_ effects: [UnifiedListEffect]) {
        for effect in effects {
            switch effect {
            case .loadConversation(let sessionID):
                loadConversation(sessionID)
            case .scrollSelectionIntoView:
                scrollSelectionRequest += 1
            case .focusSearchField:
                searchFocusRequests[focusSurface ?? .popover, default: 0] += 1
            case .focusList:
                if let surface = focusSurface { onFocusList(surface) }
            case .focusConversationPane:
                if let surface = focusSurface { paneFocusRequests[surface, default: 0] += 1 }
            case .refetchHistory:
                performSearch()
            case .refetchHistoryLater(let seconds):
                // A newer schedule replaces a pending one (§4.6: overlapping
                // triggers may coalesce).
                delayedRefetchGeneration += 1
                let generation = delayedRefetchGeneration
                schedule(seconds) { [weak self] in
                    guard let self, generation == self.delayedRefetchGeneration else { return }
                    self.performSearch()
                }
            case .sendMark(let change):
                sendMark(change)
            case .persistCollapsedSections(let sections):
                CollapsedSections.save(sections, to: defaults)
            case .persistPaneSize(let size):
                defaults.set(size.rawValue, forKey: MainSurfaceDefaultsKeys.bottomPaneSize)
            case .showRowMenu(let key):
                presentRowMenu(for: key)
            case .scrollListToTop:
                normalListScrollAnchor = listScrollAnchor
                listScrollAnchor = nil
                isListScrollRestorePending = true
                scrollToTopRequest += 1
            case .restoreListScroll:
                let anchor = normalListScrollAnchor
                normalListScrollAnchor = nil
                isListScrollRestorePending = true
                if let anchor, list.visibleRows.contains(where: { $0.id == anchor.key }) {
                    listScrollAnchor = anchor
                    scrollRestoreRequest += 1
                } else {
                    // Never scrolled, or its row left the normal list: the
                    // normal list starts at its top rather than at the
                    // Archive view's offset.
                    listScrollAnchor = nil
                    scrollToTopRequest += 1
                }
            case .makeSurfaceKey:
                if let surface = focusSurface { onMakeSurfaceKey(surface) }
            case .invoke(let invocation):
                invoke(invocation)
            case .scheduleDragRefusalDismiss(let id, let seconds):
                schedule(seconds) { [weak self] in
                    self?.send(.dragRefusalDismissDue(id: id))
                }
            case .closePopover:
                onClosePopover()
            case .markRead(let target):
                markRead(target: target)
            case .clearSearchText:
                // A notification click or Esc in the search field cleared
                // the search (§4.5 "notification click" / "key operations").
                clearSearch()
            case .submitSearch:
                submitSearch()
            case .browseSearchHistory(let older):
                browseSearchHistory(older: older)
            case .refresh:
                refresh()
            case .nextMatch:
                navigateToNewerHit()
            case .previousMatch:
                navigateToOlderHit()
            case .increaseTextSize:
                textSize.increase()
            case .decreaseTextSize:
                textSize.decrease()
            case .resetTextSize:
                textSize.reset()
            }
        }
    }

    /// Opens the row's menu at its more button (§4.6 "Archive"). The items
    /// are the row's at this moment; a choice is sent to Core, which applies
    /// the state rules then (a conversation that became live meanwhile is
    /// unarchived again).
    private func presentRowMenu(for key: UnifiedRowKey) {
        guard let anchor = pendingMoreButtonAnchor, let surface = focusSurface,
              let row = list.visibleRows.first(where: { $0.id == key }), !row.menuItems.isEmpty else { return }
        let sessionID = row.sessionID
        openRowMenuKey = key
        onPresentRowMenu(row.menuItems, anchor, surface) { [weak self] command in
            guard let self else { return }
            self.openRowMenuKey = nil
            switch command {
            case .archive: self.send(.archiveRequested(sessionID: sessionID))
            case .unarchive: self.send(.unarchiveRequested(sessionID: sessionID))
            case nil: break
            }
        }
    }

    private func nowSeconds() -> Int64 {
        Int64(clock().timeIntervalSince1970)
    }

    /// §4.5 / §9: re-take the elapsed base every 60 seconds while visible.
    private func startClockTimer() {
        clockTimer?.invalidate()
        clockTimer = Timer.scheduledTimer(withTimeInterval: MainSurfaceRefresh.elapsedIntervalSeconds, repeats: true) { [weak self] _ in
            Task { @MainActor in
                guard let self else { return }
                self.send(.clockTicked(now: self.nowSeconds()))
            }
        }
    }

    private func setTransient(_ value: MessageTransient?, autoClear: Bool = false) {
        transientGeneration += 1
        let generation = transientGeneration
        transient = value
        guard autoClear, value != nil else { return }
        // §9: a finished Refresh's transient stays this long. A newer
        // transient replaces it and is not cleared by this timer.
        schedule(MessageTransient.displaySeconds) { [weak self] in
            guard let self, self.transientGeneration == generation else { return }
            self.transient = nil
        }
    }

    // MARK: - Index on open (§4.6)

    /// The `label`s of the two index streams (§4.6: the index on open and
    /// the conversation pane's own index).
    static let openIndexLabel = "index on open"
    static let paneIndexLabel = "conversation pane index"

    private func runIndexThenSearch() {
        indexRequest?.cancel()
        indexGeneration += 1
        indexSucceeded = false
        let generation = indexGeneration
        indexRequest = requester.stream(
            .conversationsIndex,
            label: Self.openIndexLabel,
            onLine: { [weak self] line in
                guard let self, generation == self.indexGeneration else { return }
                self.handleIndexLine(line)
            },
            completion: { [weak self] end in
                guard let self, generation == self.indexGeneration else { return }
                if end == .closed, !self.indexSucceeded {
                    surfaceLog.error("index stream ended without a done line")
                }
                self.handleIndexFinished(succeeded: end == .closed && self.indexSucceeded)
            }
        )
    }

    private func handleIndexLine(_ line: String) {
        guard let event = IndexProgressEvent.decode(line) else { return }
        switch event {
        case .start(let total, let fullBuild):
            // Only a full build (§4.4 `full_build`) hides History and
            // disables the search field (§4.6 / §8.34). An incremental
            // catch-up keeps the previous History, selection and page. The
            // latest start wins (a relayed stream can hand over builders).
            if fullBuild != list.isFullBuild {
                send(.fullBuildChanged(fullBuild))
            }
            noteIndexProgress(done: 0, total: total)
        case .progress(let done, let total):
            noteIndexProgress(done: done, total: total)
        case .done:
            indexProgress = nil
            indexSucceeded = true
        case .error(let message):
            surfaceLog.error("index error: \(message, privacy: .public)")
        }
    }

    /// The message line's `Indexing N of M…` (§4.6). A warm index reports
    /// total 0 and stays silent.
    private func noteIndexProgress(done: Int, total: Int) {
        guard total > 0 else { return }
        indexProgress = IndexProgress(done: done, total: total)
    }

    /// `succeeded`: the stream delivered `done` and closed (§4.2); an
    /// `error` line, a stream that ended without `done`, and no answer are
    /// failures.
    private func handleIndexFinished(succeeded: Bool) {
        indexProgress = nil
        if list.isFullBuild {
            send(.fullBuildChanged(false))
        }
        guard succeeded else {
            // §4.6: show the error; the previous History stays (none if
            // there was none). Recovery comes with the next trigger.
            messageError = .indexFailed
            send(.historyFetchFailed)
            // §4.6: a surface-shown reload whose index failed gets no
            // search; show follows the index instead.
            if let load = paneLoad, load.phase == .awaitingSearch, load.trigger == .surfaceShown {
                notePaneSearchFinished()
            }
            return
        }
        performSearch()
    }

    // MARK: - Search (§4.6)

    /// Typing edits the text only: the list, the hits and the searched
    /// query stay. An edit other than a history entry ends the history
    /// browsing.
    private func queryDidChange() {
        if !isApplyingHistoryEntry {
            historyBrowser.reset()
        }
    }

    /// Enter in the search field (§4.6 "search field"): non-blank text
    /// searches at once and is recorded in the history; empty text ends the
    /// search. Focus stays in the field.
    func submitSearch() {
        guard !list.isFullBuild else {
            surfaceLog.notice("search submit dropped: search disabled during index build")
            return
        }
        switch SearchSubmission.decide(fieldText: query) {
        case .search(let searched):
            historyBrowser.reset()
            searchHistory.push(searched)
            searchHistory.save(to: defaults)
            setSearchedQuery(searched)
            performSearch()
        case .endSearch:
            guard searchedQuery != nil else {
                historyBrowser.reset()
                query = ""
                return
            }
            clearSearch()
        }
    }

    /// Esc in the search field with text, the clear button and a
    /// notification click (§4.5 / §4.6): empty the field, end the search and
    /// show the browse list at once. Results of searches started before it
    /// are stale, so an older filtered result cannot hide a row the click
    /// selected; the list's Running filter stays suspended until the result
    /// of the browse search started here arrives.
    func clearSearch() {
        historyBrowser.reset()
        query = ""
        setSearchedQuery(nil)
        invalidateInFlightSearches()
        guard !list.isFullBuild else { return }
        performSearch()
    }

    /// ↑ (`older`) / ↓ in the search field: show a history entry, or the
    /// text typed before the browsing started. Never searches.
    func browseSearchHistory(older: Bool) {
        let entries = searchHistory.entries
        let text = older
            ? historyBrowser.older(entries: entries, currentText: query)
            : historyBrowser.newer(entries: entries)
        guard let text else { return }
        isApplyingHistoryEntry = true
        query = text
        isApplyingHistoryEntry = false
    }

    /// "Searching" follows the searched query at once (§4.5 "collapsing
    /// sections"): Running and History show open, headings and drags stop,
    /// and a drag in progress is cancelled, before any result arrives.
    /// Highlights and the counter follow it at once, without moving the
    /// scroll (§4.6).
    private func setSearchedQuery(_ newValue: String?) {
        let changed = newValue != searchedQuery
        searchedQuery = newValue
        let active = newValue != nil
        if active != list.isQueryValid {
            send(.queryValidityChanged(active))
        }
        guard changed else { return }
        recomputeHits()
        pushHitsToPane(scrollToCurrent: false)
    }

    /// Send `conversations_search` for the searched query; no active search
    /// browses (an empty query — §4.6). Cancels any in-flight search
    /// (several triggers coalesce into the newest run).
    private func performSearch() {
        // NFC before dispatch (§4.6 / §8.38(12)); the daemon normalizes too.
        let raw = searchedQuery ?? ""
        let issue = ConversationsQuery.shouldIssueSearch(raw)
        searchRequest?.cancel()
        searchGeneration += 1
        let generation = searchGeneration
        surfaceLog.notice(
            "search gen \(generation) dispatch chars=\(raw.count) terms=\(ConversationsQuery.validTerms(raw).count) browse=\(!issue)"
        )
        searchRequest = requester.send(
            .conversationsSearch(query: issue ? raw : ""), decode: ConversationSearchResult.decode
        ) { [weak self] result in
            guard let self else { return }
            guard generation == self.searchGeneration else {
                surfaceLog.notice("search gen \(generation) result dropped as stale (current gen \(self.searchGeneration))")
                return
            }
            self.handleSearchResult(result, generation: generation, filtered: issue)
        }
    }

    /// Drops the result of every search started so far: the running one is
    /// cancelled and its generation is no longer current.
    private func invalidateInFlightSearches() {
        searchRequest?.cancel()
        searchRequest = nil
        searchGeneration += 1
    }

    private func handleSearchResult(
        _ result: Result<ConversationSearchResult, DaemonRequestFailure>, generation: Int, filtered: Bool
    ) {
        guard case .success(let decoded) = result else {
            surfaceLog.notice("search gen \(generation) failed")
            // §4.6: keep the previous result, show the error.
            messageError = .searchFailed
            send(.historyFetchFailed)
            noteRefreshSearchFinished(succeeded: false)
            notePaneSearchFinished()
            return
        }
        // §4.6: an error clears on the next successful fetch.
        messageError = nil
        send(.historyDelivered(decoded.conversations, isFiltered: filtered))
        noteRefreshSearchFinished(succeeded: true)
        notePaneSearchFinished()
    }

    /// The first search result to land during a Refresh is the Refresh's
    /// search (a newer search trigger replaces the Refresh's own run, and
    /// its result stands for it).
    private func noteRefreshSearchFinished(succeeded: Bool) {
        guard isRefreshing, refreshSearchSucceeded == nil else { return }
        refreshSearchSucceeded = succeeded
        settleRefreshIfFinished()
    }

    /// §4.6: once both the search and the reconcile have finished, the
    /// outcome of §4.6's table replaces `Refreshing…` at once (no minimum
    /// display time).
    private func settleRefreshIfFinished() {
        guard isRefreshing,
              let searchSucceeded = refreshSearchSucceeded,
              let reconcile = refreshReconcile else { return }
        // A denial (`raisesAutomationWarning`) needs nothing more here: the
        // warning row follows the reconcile status, which reached AppState
        // through `onReconcileStatus` and the subscribe stream.
        let outcome = RefreshOutcome.decide(searchSucceeded: searchSucceeded, reconcile: reconcile)
        isRefreshing = false
        if let transient = outcome.transient {
            setTransient(transient, autoClear: true)
        } else if transient == .refreshing {
            setTransient(nil)
        }
    }

    // MARK: - Conversation pane (show) — §4.6

    /// The session_id of the conversation the pane shows; nil while no pane
    /// is on screen, nothing is selected, or the row has no session_id.
    private var paneSessionID: String? {
        guard list.isConversationPaneVisible, let sessionID = list.selection?.sessionID,
              !sessionID.isEmpty else { return nil }
        return sessionID
    }

    /// The first load of a conversation (§4.6 "conversation pane"): the pane
    /// is cleared, then a Running row's conversation runs index and then
    /// show (show reads the index as it is), a Starred / Recent / Archive
    /// view row's runs show only.
    private func loadConversation(_ sessionID: String) {
        detail = nil
        renderedMessages = []
        hits = []
        currentHitIndex = nil
        paneLoadError = nil
        paneShowsNoConversation = false
        paneReloadPending = false
        paneReloadPendingFollowUp = false
        var isRunningRow = false
        if case .running = list.selection?.key { isRunningRow = true }
        startPaneLoad(PaneLoad(
            sessionID: sessionID, trigger: .firstLoad,
            phase: isRunningRow ? .indexing : .showing, schedulesFollowUp: false))
    }

    /// A reload trigger (§4.6 "conversation pane reload"). While a pane load
    /// is in flight (waiting for an index or a search included), the
    /// triggers collapse into one rerun after it.
    private enum PaneReloadTrigger {
        case statusChange
        case surfaceShown
        case refresh
    }

    private func requestPaneReload(_ trigger: PaneReloadTrigger) {
        guard let sessionID = paneSessionID else { return }
        if paneLoad != nil {
            paneReloadPending = true
            if trigger == .statusChange { paneReloadPendingFollowUp = true }
            return
        }
        switch trigger {
        case .statusChange:
            startPaneLoad(PaneLoad(sessionID: sessionID, trigger: .statusChange, phase: .indexing, schedulesFollowUp: true))
        case .surfaceShown:
            startPaneLoad(PaneLoad(sessionID: sessionID, trigger: .surfaceShown, phase: .awaitingSearch, schedulesFollowUp: false))
        case .refresh:
            startPaneLoad(PaneLoad(sessionID: sessionID, trigger: .refresh, phase: .awaitingSearch, schedulesFollowUp: false))
        }
    }

    private func startPaneLoad(_ load: PaneLoad) {
        // §4.6: a pending follow-up does not run once another load starts.
        cancelPaneFollowUp()
        paneIndexRequest?.cancel()
        paneIndexRequest = nil
        showRequest?.cancel()
        showRequest = nil
        paneLoadGeneration += 1
        paneLoad = load
        switch load.phase {
        case .indexing: runPaneIndex()
        case .showing: runPaneShow()
        case .awaitingSearch: break
        }
    }

    /// The pane's `conversations_index` (catch-up only). Its progress, full
    /// build state, and failure are not shown and change no list state;
    /// show runs after it however it ended (§4.6).
    private func runPaneIndex() {
        let generation = paneLoadGeneration
        paneIndexRequest = requester.stream(
            ConversationPaneReload.indexRequest,
            label: Self.paneIndexLabel,
            onLine: { _ in },
            completion: { [weak self] _ in
                guard let self, generation == self.paneLoadGeneration else { return }
                self.paneIndexRequest = nil
                self.runPaneShow()
            }
        )
    }

    /// The first search result after a surface-shown or Refresh trigger
    /// (success or failure, a replacing search included) stands for that
    /// trigger's search: show follows (§4.6).
    private func notePaneSearchFinished() {
        guard let load = paneLoad, load.phase == .awaitingSearch else { return }
        guard paneSessionID == load.sessionID else {
            // The conversation went away from the pane meanwhile.
            paneLoad = nil
            paneReloadPending = false
            paneReloadPendingFollowUp = false
            return
        }
        runPaneShow()
    }

    private func runPaneShow() {
        guard var load = paneLoad else { return }
        load.phase = .showing
        paneLoad = load
        let generation = paneLoadGeneration
        showRequest = requester.send(
            .conversationsShow(sessionID: load.sessionID),
            decode: { line -> ConversationShowResponse? in
                let response = ConversationShowResponse.decode(line)
                return response == .failed ? nil : response
            }
        ) { [weak self] result in
            guard let self, generation == self.paneLoadGeneration else { return }
            self.showRequest = nil
            self.paneLoadFinished((try? result.get()) ?? .failed)
        }
    }

    private func paneLoadFinished(_ result: ConversationShowResponse) {
        guard let load = paneLoad else { return }
        paneLoad = nil
        // A conversation that left the pane meanwhile: the result is dropped.
        guard paneSessionID == load.sessionID else {
            paneReloadPending = false
            paneReloadPendingFollowUp = false
            return
        }
        if load.trigger == .firstLoad {
            handleShowResult(result, sessionID: load.sessionID)
        } else {
            handleReloadResult(result, sessionID: load.sessionID)
        }
        if paneReloadPending {
            let followUp = paneReloadPendingFollowUp
            paneReloadPending = false
            paneReloadPendingFollowUp = false
            // §4.6: the follow-up runs after the rerun when the completed
            // load or any trigger merged into the rerun was a status change.
            startPaneLoad(PaneLoad(sessionID: load.sessionID, trigger: .rerun, phase: .indexing,
                                   schedulesFollowUp: followUp || load.schedulesFollowUp))
        } else if load.schedulesFollowUp {
            schedulePaneFollowUp(load.sessionID)
        }
    }

    /// §4.6 / §9: once more after the delay, unless another load starts,
    /// the conversation changes, or no surface is shown meanwhile. The
    /// follow-up schedules nothing after it.
    private func schedulePaneFollowUp(_ sessionID: String) {
        paneFollowUpGeneration += 1
        let generation = paneFollowUpGeneration
        schedule(ConversationPaneReload.followUpSeconds) { [weak self] in
            guard let self, generation == self.paneFollowUpGeneration, self.visibleSurface != nil,
                  self.paneLoad == nil, self.paneSessionID == sessionID else { return }
            self.startPaneLoad(PaneLoad(sessionID: sessionID, trigger: .followUp, phase: .indexing, schedulesFollowUp: false))
        }
    }

    private func cancelPaneFollowUp() {
        paneFollowUpGeneration += 1
    }

    private func handleShowResult(_ result: ConversationShowResponse, sessionID: String) {
        var isRunningRow = false
        if case .running = list.selection?.key { isRunningRow = true }
        switch ConversationShowOutcome.classify(response: result, isRunningRow: isRunningRow) {
        case .messages:
            guard case .conversation(let loaded) = result else {
                paneLoadError = Self.loadFailedText
                return
            }
            showFromStart(loaded, sessionID: sessionID)
        case .noConversation:
            paneLoadError = nil
            paneShowsNoConversation = true
        case .unavailable:
            // Assumption (§4.6 gives no wording): the one-line texts below.
            paneLoadError = Self.unavailableText
        case .failed:
            paneLoadError = Self.loadFailedText
        }
    }

    /// The conversation from the start (§4.6 "conversation pane"): the
    /// remembered scroll position, else the bottom; the initial hit is the
    /// latest.
    private func showFromStart(_ loaded: ConversationDetail, sessionID: String) {
        paneLoadError = nil
        paneShowsNoConversation = false
        detail = loaded
        renderedMessages = loaded.messages.map { RenderedMessage(role: $0.role, text: $0.text) }
        recomputeHits()
        let elapsed = elapsedText(for: loaded, sessionID: sessionID)
        paneElapsedText = elapsed
        webPane.load(
            messages: loaded.messages, rendered: renderedMessages,
            anchorSeq: scrollMemory[sessionID], elapsed: elapsed
        )
        lastPaneRender = .load
        pushHitsToPane(scrollToCurrent: scrollMemory[sessionID] == nil)
    }

    /// A reload's show result (§4.6 "applying the result"). A failure keeps
    /// what the pane shows (the conversation, `No conversation to show`, or
    /// the error line) and shows no new error: a reload also runs without
    /// any user action.
    private func handleReloadResult(_ result: ConversationShowResponse, sessionID: String) {
        guard case .conversation(let loaded) = result else { return }
        guard let shown = detail, paneLoadError == nil, !paneShowsNoConversation else {
            showFromStart(loaded, sessionID: sessionID)
            return
        }
        let change = ConversationPaneUpdate.classify(displayed: shown.messages, fetched: loaded.messages)
        let hadHits = !hits.isEmpty
        let previousHitIndex = currentHitIndex
        let previousRendered = renderedMessages
        detail = loaded
        renderedMessages = loaded.messages.enumerated().map { index, message in
            // Unchanged messages keep their rendering.
            switch change {
            case .unchanged, .appended:
                if index < previousRendered.count { return previousRendered[index] }
            case .replaced:
                break
            }
            return RenderedMessage(role: message.role, text: message.text)
        }
        // §4.6 "hits": the current position stays on the same occurrence
        // unless there was no hit before or the list renders again (then
        // the latest occurrence). The scroll never moves to a hit here.
        let keptHitIndex: Int?
        switch change {
        case .unchanged, .appended:
            keptHitIndex = hadHits ? previousHitIndex : nil
        case .replaced:
            keptHitIndex = nil
        }
        recomputeHits(keeping: keptHitIndex)
        let elapsed = elapsedText(for: loaded, sessionID: sessionID)
        paneElapsedText = elapsed
        webPane.update(messages: loaded.messages, rendered: renderedMessages, change: change, elapsed: elapsed)
        lastPaneRender = .update(change)
        pushHitsToPane(scrollToCurrent: false)
    }

    /// The end marker's elapsed time (§4.6): from show's `updated_at`, else
    /// (a response without the field) from the search result's.
    private func elapsedText(for loaded: ConversationDetail, sessionID: String) -> String? {
        let updatedAt = loaded.updatedAt ?? list.history?.first { $0.sessionID == sessionID }?.updatedAt
        return updatedAt.map { ElapsedTime.format(seconds: nowSeconds() - $0) }
    }

    static let unavailableText = "Conversation no longer available"
    static let loadFailedText = "Failed to load conversation"

    /// `keeping`: the current position to keep when it is still a hit (a
    /// reload that kept the messages); otherwise the position is the latest
    /// hit. `currentHitIndex` is assigned once.
    private func recomputeHits(keeping kept: Int? = nil) {
        guard detail != nil else {
            hits = []
            currentHitIndex = nil
            return
        }
        let terms = ConversationsQuery.validTerms(searchedQuery ?? "")
        let found = ConversationHits.locations(messageTexts: renderedMessages.map(\.renderedText), terms: terms)
        hits = found
        if let kept, found.indices.contains(kept) {
            currentHitIndex = kept
        } else {
            // §4.6: the initial position is the latest hit.
            currentHitIndex = found.isEmpty ? nil : found.count - 1
        }
    }

    private func pushHitsToPane(scrollToCurrent: Bool) {
        guard detail != nil else { return }
        webPane.setHits(hits, rendered: renderedMessages, current: currentHitIndex)
        if scrollToCurrent, let currentHitIndex {
            webPane.jump(to: currentHitIndex)
        }
    }

    private func jumpToHit(_ index: Int) {
        guard hits.indices.contains(index) else { return }
        currentHitIndex = index
        webPane.jump(to: index)
    }

    // MARK: - Row verbs (§4.5 "action buttons", §4.6 "Resume and Branch" / "Jump")

    private func invoke(_ invocation: RowInvocation) {
        let decode: (String) -> RowVerbResult?
        switch invocation {
        case .jump:
            decode = { line in FocusResult.decode(line).map { RowVerbResult(focus: $0) } }
        case .resume, .branch:
            decode = { line in ResumeWindowResult.decode(line).map { RowVerbResult(resume: $0) } }
        }
        requester.send(invocation.daemonRequest(terminal: resumeTerminal()), decode: decode) { [weak self] result in
            // A failed or unreadable answer is logged by the requester.
            self?.handleInvocationFinished(invocation, result: (try? result.get()) ?? .failed)
        }
    }

    private func handleInvocationFinished(_ invocation: RowInvocation, result: RowVerbResult) {
        let outcome = RowInvocationOutcome.classify(invocation, result: result)
        switch outcome {
        case .succeeded(let refetch):
            if refetch {
                performSearch()
            }
        case .targetNotFound:
            break
        case .permissionDenied:
            onPermissionDenied()
        case .failed(let error):
            messageError = error
        }
        if outcome.closesPopover, visibleSurface == .popover {
            onClosePopover()
        }
    }
}
