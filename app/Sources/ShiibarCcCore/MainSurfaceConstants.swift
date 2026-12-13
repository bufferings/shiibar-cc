// Numbers, persisted keys, and size arithmetic for the popover and the
// window (DESIGN.md §4.5 / §8.49 / §9). Reading screens, applying frames,
// firing haptics and the UserDefaults IO live in the app target; the values
// and the decisions live here so tests can pin them to §9.

import CoreGraphics
import Foundation

/// UserDefaults keys and the window frame autosave name (M44 brief, global
/// rules).
public enum MainSurfaceDefaultsKeys {
    /// Remembered popover height (points, Double).
    public static let popoverHeight = "cc.shiibar.popoverHeight"
    /// Remembered right-layout list column width (points, Double). Absent
    /// while the width follows the text size (§4.5 "column boundary drag").
    public static let listColumnWidth = "cc.shiibar.listColumnWidth"
    /// Window pin ("Keep on top"), Bool.
    public static let windowKeepOnTop = "cc.shiibar.windowKeepOnTop"
    /// The closed headings' names (`ListHeading` raw values: running,
    /// history, starred, recent), [String] (§4.5 "collapsing sections").
    public static let collapsedSections = "cc.shiibar.collapsedSections"
    /// The surface form (`SurfaceForm` raw value: popover, window), String
    /// (§4.5 "surface form").
    public static let surfaceForm = "cc.shiibar.surfaceForm"
    /// Where the window shows the conversation pane (`PaneLayout` raw
    /// value: right, bottom), String (§4.5 "pane layout"). The popover
    /// always shows it at the bottom and does not read this.
    public static let paneLayout = "cc.shiibar.paneLayout"
    /// The bottom pane's step (`PaneSize` raw value: minimized, normal,
    /// maximized), String (§4.5 "bottom pane").
    public static let bottomPaneSize = "cc.shiibar.bottomPaneSize"
    /// The bottom pane's height at the normal step, as a fraction of the
    /// area between the header row and the bottom panel, Double (§4.5
    /// "bottom pane").
    public static let bottomPaneFraction = "cc.shiibar.bottomPaneFraction"
    /// The queries searched with Enter, newest first, [String] (§4.6
    /// "search field": `SearchHistory`).
    public static let searchHistory = "cc.shiibar.searchHistory"
    /// `NSWindow.setFrameAutosaveName` for the single window.
    public static let mainWindowFrameAutosaveName = "cc.shiibar.mainWindow"
}

/// The form the list is shown in (§4.5 "surface form", §8.61): the tray
/// icon click and the global hotkey open and close the surface of the
/// current form. Only `Open in window` and `Open in popover` change it;
/// closing the window does not. Persisted, so it survives a relaunch.
public enum SurfaceForm: String, Equatable, Sendable {
    case popover
    case window

    /// §4.5: the form without a stored value, or with an invalid one.
    public static let defaultForm: SurfaceForm = .popover

    /// The form a stored UserDefaults entry stands for: the default form for
    /// a missing entry, a non-string value, or a string that names no form.
    /// The caller does not write the result back.
    public static func fromStored(_ stored: Any?) -> SurfaceForm {
        guard let raw = stored as? String, let form = SurfaceForm(rawValue: raw) else { return defaultForm }
        return form
    }
}

/// The window pin (§4.5 "pin (Keep on Top)"): default OFF; only the window
/// level changes while ON.
public enum WindowKeepOnTop {
    /// §4.5: default OFF. A missing UserDefaults value must read as this.
    public static let defaultEnabled = false
}

/// Refresh cadence while the popover or the window is visible (§4.5
/// "updates while visible", §9).
public enum MainSurfaceRefresh {
    /// §9: re-take the elapsed-time base every 60 seconds while visible.
    public static let elapsedIntervalSeconds: Double = 60
    /// §9 / §4.6 "History refetch triggers": after a Running row disappears,
    /// History is refetched at once and once more after this delay (the
    /// ending process may still be alive at the first fetch, so the
    /// conversation would still read as live).
    public static let endedRowSecondRefetchSeconds: Double = 2
}

/// The Recent section's display cap (§4.6 "Recent section", §9).
public enum RecentDisplayLimit {
    /// §9: Recent shows at most this many rows (after the Running, Starred
    /// and archived exclusions), and so does the Archive view. The Running
    /// and Starred sections are never capped, and the cap applies to
    /// display only — the search result itself (Running titles, the result
    /// count) is whole.
    public static let maxRows = 100
}

/// Where the conversation pane sits next to the list (§4.5 "pane
/// layout", §8.78). The window shows the one the user picked with the
/// header row's two icons; the popover is always `.bottom`. The window's
/// width never switches it.
public enum PaneLayout: String, Equatable, Sendable {
    /// The list on the left, the conversation pane on the right.
    case right
    /// The list on top, the conversation pane below it.
    case bottom

    /// §4.5: the window's layout without a stored value, or with an
    /// invalid one.
    public static let windowDefault: PaneLayout = .right

    /// The layout a stored UserDefaults entry stands for: the window's
    /// default for a missing entry, a non-string value, or a string that
    /// names no layout. The caller does not write the result back.
    public static func fromStored(_ stored: Any?) -> PaneLayout {
        guard let raw = stored as? String, let layout = PaneLayout(rawValue: raw) else { return windowDefault }
        return layout
    }
}

/// The bottom pane's step (§4.5 "bottom pane"). ⌘↓ / ⌘↑ move it one step
/// at a time; the title row's step control sets it directly; a divider
/// drag sets it from where the divider is released.
public enum PaneSize: String, Equatable, Sendable {
    /// Only the divider band stays under the list.
    case minimized
    /// The pane at the remembered height (`BottomPane.defaultFraction`
    /// without one).
    case normal
    /// The pane fills the area under the header row; the list is hidden.
    case maximized

    /// §4.5: the step without a stored value, or with an invalid one.
    public static let defaultSize: PaneSize = .normal

    /// One step down (⌄, ⌘↓): maximized -> normal -> minimized. Minimized
    /// stays.
    public var steppedDown: PaneSize {
        switch self {
        case .maximized: return .normal
        case .normal, .minimized: return .minimized
        }
    }

    /// One step up (⌃, ⌘↑): minimized -> normal -> maximized. Maximized
    /// stays.
    public var steppedUp: PaneSize {
        switch self {
        case .minimized: return .normal
        case .normal, .maximized: return .maximized
        }
    }

    /// The step a stored UserDefaults entry stands for (the default for a
    /// missing or invalid entry). The caller does not write it back.
    public static func fromStored(_ stored: Any?) -> PaneSize {
        guard let raw = stored as? String, let size = PaneSize(rawValue: raw) else { return defaultSize }
        return size
    }
}

/// The bottom pane's geometry (§4.5 "bottom pane", §9). Heights are of the
/// pane block: the divider band, the title row and the messages. The area
/// is the height between the header row and the bottom panel.
public enum BottomPane {
    /// §9: the divider band's thickness, its 1pt lines at both edges
    /// included. The right layout's vertical band has the same thickness.
    public static let bandThickness: Double = 9
    /// §9: the grip at the band's center (along the band, across it).
    public static let gripLength: Double = 28
    public static let gripThickness: Double = 3
    /// §9: the normal step's height without a remembered one, and the
    /// height a double click on the band goes back to.
    public static let defaultFraction: Double = 0.5
    /// §9: a drag released within this distance of either end minimizes or
    /// maximizes the pane instead of stopping there.
    public static let snapDistance: Double = 28
    /// §9: a press on the band moves this far before it counts as a drag;
    /// a press released sooner is a click.
    public static let dragStartDistance: Double = 4

    /// The remembered fraction a stored UserDefaults entry stands for: nil
    /// for a missing entry, a non-number (a Boolean included), or a number
    /// outside (0, 1].
    public static func fractionFromStored(_ stored: Any?) -> Double? {
        guard let number = stored as? NSNumber,
              CFGetTypeID(number) != CFBooleanGetTypeID() else { return nil }
        let value = number.doubleValue
        guard value.isFinite, value > 0, value <= 1 else { return nil }
        return value
    }

    /// The pane block's height for a step. `minimumHeight` is the band and
    /// the title row together: the normal step never shows less, and never
    /// more than the area.
    public static func height(size: PaneSize, fraction: Double, area: Double, minimumHeight: Double) -> Double {
        switch size {
        case .minimized: return min(bandThickness, area)
        case .maximized: return area
        case .normal: return max(min(fraction * area, area), min(minimumHeight, area))
        }
    }

    /// The pane block's height shown while the band is dragged to
    /// `pointerHeight` (§4.5 "bottom pane"): it follows the pointer but
    /// stays between the band and title row (`minimumHeight`) and the
    /// area, so the title row is never cut. The release still reads the
    /// pointer's height (`release`), so dragging below the title row and
    /// releasing there minimizes.
    public static func dragDisplayHeight(pointerHeight: Double, area: Double, minimumHeight: Double) -> Double {
        min(max(pointerHeight, min(minimumHeight, area)), area)
    }

    /// Where a divider drag released at `height` leaves the pane: minimized
    /// within `snapDistance` above `minimumHeight`, maximized within
    /// `snapDistance` of the area's top, else the normal step at that
    /// height (the new fraction). A minimized or maximized result keeps the
    /// remembered fraction (nil).
    public static func release(height: Double, area: Double, minimumHeight: Double) -> (size: PaneSize, fraction: Double?) {
        guard area > 0 else { return (.normal, nil) }
        if height < minimumHeight + snapDistance { return (.minimized, nil) }
        if height > area - snapDistance { return (.maximized, nil) }
        return (.normal, height / area)
    }

    /// The bottom pane's step and height changes move the split in this
    /// many seconds with an ease-out curve (`stepAnimationDuration(for:
    /// reduceMotion:)`).
    public static let stepAnimationDuration: Double = 0.18

    /// How long the split takes to reach the height a change leaves: the
    /// operations that change the step or the remembered height move it in
    /// `stepAnimationDuration`; a drag in progress, a layout switch, and
    /// any other change (a window resize, a text size change, the first
    /// appearance: no cause) move it at once (nil). With the system's
    /// "Reduce motion" setting on, nothing moves gradually.
    public static func stepAnimationDuration(for cause: PaneChangeCause?, reduceMotion: Bool) -> Double? {
        guard !reduceMotion, let cause else { return nil }
        switch cause {
        case .stepButton, .stepKey, .bandClick, .bandDoubleClick, .titleDoubleClick, .bandRelease:
            return stepAnimationDuration
        case .bandDrag, .layoutSwitch:
            return nil
        }
    }
}

/// The operation that changed the split between the list and the bottom
/// pane (`BottomPane.stepAnimationDuration(for:reduceMotion:)`).
public enum PaneChangeCause: Equatable, Sendable {
    /// A segment of the title row's step control.
    case stepButton
    /// ⌘↓ / ⌘↑.
    case stepKey
    /// A click on the minimized band.
    case bandClick
    /// A double click on the band.
    case bandDoubleClick
    /// A double click on the title row.
    case titleDoubleClick
    /// The end of a band drag: the pane stays where it was released or
    /// snaps to an end.
    case bandRelease
    /// A band drag in progress: the pane follows the pointer.
    case bandDrag
    /// The window's layout icons (the right / bottom layout).
    case layoutSwitch
}

/// Window and layout sizes (§9).
public enum MainWindowMetrics {
    /// §9: first-open window size (centered on the display, §4.5). In the
    /// right layout the window opens at least `minimumWidth(for:)` wide.
    public static let initialWidth: Double = 420
    public static let initialHeight: Double = 640
    /// §9: minimum window size in the bottom layout.
    public static let minimumWidth: Double = 360
    public static let minimumHeight: Double = 300
    /// §9: the right layout's minimum window width: the list column's
    /// minimum plus the conversation pane's minimum (240 + 280 = 520pt).
    public static let rightLayoutMinimumWidth: Double = ListColumnWidth.minimum + ListColumnWidth.paneMinimum

    /// The minimum content width for a layout (§4.5 "pane layout").
    public static func minimumWidth(for layout: PaneLayout) -> Double {
        layout == .right ? rightLayoutMinimumWidth : minimumWidth
    }

    /// The first-open content width for a layout.
    public static func initialWidth(for layout: PaneLayout) -> Double {
        max(initialWidth, minimumWidth(for: layout))
    }

    /// A proposed window frame size clamped to the frame size of the minimum
    /// content size (§9), width and height independently. The window
    /// delegate applies it to every user resize, so the minimum holds
    /// whatever resets the window's `contentMinSize`.
    public static func clampedFrameSize(_ proposed: CGSize, minimumFrameSize: CGSize) -> CGSize {
        CGSize(width: max(proposed.width, minimumFrameSize.width),
               height: max(proposed.height, minimumFrameSize.height))
    }

    /// A frame (AppKit coordinates, origin at the bottom left) grown to at
    /// least `minimumFrameSize`, keeping its top-left corner: a remembered
    /// frame smaller than the minimum opens at the minimum. A frame that
    /// already fits is returned unchanged.
    public static func frameRaisedToMinimum(_ frame: CGRect, minimumFrameSize: CGSize) -> CGRect {
        let size = clampedFrameSize(frame.size, minimumFrameSize: minimumFrameSize)
        guard size != frame.size else { return frame }
        return CGRect(x: frame.minX, y: frame.maxY - size.height, width: size.width, height: size.height)
    }
}

/// Popover height rules (§4.5 "popover", §9). The width follows the text
/// size (`TextSize.popoverWidth`); the heights below do not.
public enum PopoverHeight {
    /// §9: first-open height, also the snap target while dragging.
    public static let initial: Double = 640
    /// §9: minimum height.
    public static let minimum: Double = 300
    /// §9: the bottom drag area's height.
    public static let dragHandleHeight: Double = 8
    /// §9: while dragging, a height within this distance of `initial`
    /// (inclusive) snaps to `initial`.
    public static let snapDistance: Double = 12

    /// Clamp a height into [minimum, maximum]. `maximum` is the tallest
    /// height that fits the display's visible area (computed by the app from
    /// the screen). When the display is shorter than `minimum`, fitting the
    /// display wins.
    public static func clamp(_ height: Double, maximum: Double) -> Double {
        min(max(height, minimum), maximum)
    }

    /// The height to open with (§4.5/§9): the remembered height when one
    /// exists (non-nil and > 0), else `initial`, clamped. A remembered value
    /// above the maximum opens at the maximum; the stored value itself is
    /// NOT rewritten (§9) — this function has no side effects, the caller
    /// must not persist its result.
    public static func heightToOpen(stored: Double?, maximum: Double) -> Double {
        let desired: Double
        if let stored, stored > 0 {
            desired = stored
        } else {
            desired = initial
        }
        return clamp(desired, maximum: maximum)
    }

    /// Whether a cursor-following height is inside the snap range (§9:
    /// within 12pt of `initial`, inclusive).
    public static func isInSnapRange(_ height: Double) -> Bool {
        abs(height - initial) <= snapDistance
    }
}

/// One bottom-edge drag of the popover (§4.5 "popover"): the height follows
/// the cursor, snaps to the initial height while within the snap range, and
/// fires one haptic (`NSHapticFeedbackManager` `.alignment`) each time the
/// drag ENTERS the range. The app creates one at mouse-down, feeds every
/// drag event, applies `height`, and persists the last `height` at
/// mouse-up.
public struct PopoverHeightDrag: Equatable, Sendable {
    /// The popover height at mouse-down.
    public let startHeight: Double
    /// Whether the previous update was inside the snap range.
    public private(set) var isSnapped: Bool
    /// The height to apply now.
    public private(set) var height: Double

    public init(startHeight: Double) {
        self.startHeight = startHeight
        self.height = startHeight
        // Starting inside the range does not count as entering it: a haptic
        // fires only on a transition from outside to inside.
        self.isSnapped = PopoverHeight.isInSnapRange(startHeight)
    }

    /// Feed the cursor's vertical travel since mouse-down (positive = the
    /// bottom edge moved down = taller). Returns whether to fire the haptic
    /// now. The raw (cursor-following) height decides the snap; the result
    /// is then clamped to [minimum, maximum].
    public mutating func update(dragDelta: Double, maximum: Double) -> Bool {
        let raw = startHeight + dragDelta
        let inRange = PopoverHeight.isInSnapRange(raw)
        let entered = inRange && !isSnapped
        isSnapped = inRange
        height = PopoverHeight.clamp(inRange ? PopoverHeight.initial : raw, maximum: maximum)
        return entered
    }

    /// The height to remember when the drag ends, or nil when the drag did
    /// not change the height (a click without a drag must not replace the
    /// stored height with the display-clamped one — §9).
    public var heightToPersist: Double? {
        height != startHeight ? height : nil
    }
}

/// The right layout's list column width (§4.5 "pane layout" / "column
/// boundary drag", §8.53, §9). Without a remembered width the column takes
/// the default width, which follows the text size; a remembered width wins
/// over the text size. The right layout's minimum window width
/// (`MainWindowMetrics.rightLayoutMinimumWidth`) depends on neither.
/// Everything here is used in the right layout only.
public enum ListColumnWidth {
    /// §9: the narrowest list column.
    public static let minimum: Double = 240
    /// §9: the conversation pane keeps at least this width, the divider
    /// band included, so the widest list column is the window width minus
    /// this.
    public static let paneMinimum: Double = 280
    /// §9: the drag area is the vertical divider band itself.
    public static let dragAreaWidth: Double = BottomPane.bandThickness

    /// The default width: the text size's list column width (420pt at 13).
    public static func defaultWidth(textSize: TextSize) -> Double {
        textSize.listColumnWidth
    }

    /// The widest list column for a window content width (the pane
    /// keeps `paneMinimum`).
    public static func maximum(windowWidth: Double) -> Double {
        windowWidth - paneMinimum
    }

    /// Clamp a width into [minimum, window width − paneMinimum]. When the
    /// maximum is below the minimum, the minimum wins (§4.5).
    public static func clamp(_ width: Double, windowWidth: Double) -> Double {
        max(min(width, maximum(windowWidth: windowWidth)), minimum)
    }

    /// The remembered width a stored UserDefaults entry stands for: nil
    /// (no remembered width) for a missing entry, a non-number (a Boolean
    /// included), a non-finite number, or a number at or below 0. The
    /// caller does not write the result back.
    public static func fromStored(_ stored: Any?) -> Double? {
        guard let number = stored as? NSNumber,
              CFGetTypeID(number) != CFBooleanGetTypeID() else { return nil }
        let value = number.doubleValue
        guard value.isFinite, value > 0 else { return nil }
        return value
    }

    /// The width to show (§4.5): the remembered width, or the default width
    /// when nothing is remembered, clamped into the range for the window
    /// width (below the default width + the pane's minimum, the default
    /// gives way too). No side effects:
    /// the clamped value is never persisted, so widening the window brings
    /// the remembered or default width back.
    public static func shown(remembered: Double?, windowWidth: Double, textSize: TextSize) -> Double {
        clamp(remembered ?? defaultWidth(textSize: textSize), windowWidth: windowWidth)
    }
}

/// One drag of the column boundary (§4.5 "column boundary drag"): the width
/// follows the cursor from the width shown at mouse-down, clamped into the
/// range for the window width of that moment (after overshooting an end and
/// coming back, the boundary follows the pointer again). The app creates
/// one at mouse-down, feeds every drag event, shows `width`, and persists
/// `widthToPersist` at mouse-up.
public struct ListColumnWidthDrag: Equatable, Sendable {
    /// The shown width at mouse-down.
    public let startWidth: Double
    /// The width to show now.
    public private(set) var width: Double

    public init(startWidth: Double) {
        self.startWidth = startWidth
        self.width = startWidth
    }

    /// Feed the cursor's horizontal travel since mouse-down in screen
    /// coordinates (positive = rightward = wider).
    public mutating func update(dragDelta: Double, windowWidth: Double) {
        width = ListColumnWidth.clamp(startWidth + dragDelta, windowWidth: windowWidth)
    }

    /// The width to remember when the drag ends, rounded to a whole point,
    /// or nil when the rounded end width equals the rounded shown width at
    /// the start (a click without movement, a drag back to where it began,
    /// or a drag of under half a point). Such a drag therefore neither
    /// stores a clamped value nor stops the width following the text size.
    public var widthToPersist: Double? {
        let end = width.rounded(.toNearestOrAwayFromZero)
        return end != startWidth.rounded(.toNearestOrAwayFromZero) ? end : nil
    }
}
