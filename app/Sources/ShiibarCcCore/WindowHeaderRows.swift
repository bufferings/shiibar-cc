// The window header row's horizontal widths, and when it wraps to two rows
// (DESIGN.md §4.5 "header row"; docs/window-design.html `.hrow`). The
// header buttons follow the text size while the window may stay at its
// minimum width, so at a large text size one row would leave the search
// field too narrow to use. The header then puts the traffic lights and the
// buttons on the first row and the search field across the second. The
// app's `SurfaceMetrics` / `SurfaceScale` read the values below, so the
// decision and the drawn row use one set of numbers. The popover never
// wraps: its width follows the text size.

import Foundation

public enum WindowHeaderRows {
    /// `.hrow` horizontal padding at both ends (fixed).
    public static let side: Double = 10
    /// `.hrow` gap between its items (fixed).
    public static let spacing: Double = 8
    /// Space the traffic lights take at the leading edge, the gap after
    /// them included (fixed; the OS draws them at one size).
    public static let trafficLightsWidth: Double = 78
    /// `.hb`: a header button's side at text size 13 (scaled).
    public static let buttonAtBase: Double = 24
    /// `.lay`: one layout control segment's width at text size 13 (scaled).
    public static let layoutSegmentWidthAtBase: Double = 26
    /// The line between the layout control's two segments (fixed).
    public static let layoutSegmentLine: Double = 1
    /// The window's square header buttons: Refresh, `Open in popover`, the
    /// pin and ⌄. The layout control is the fifth item.
    public static let squareButtonCount = 4
    /// The layout control's segments.
    public static let layoutSegmentCount = 2

    /// The window's buttons and the layout control, with the gaps between
    /// them, at `ratio` (`TextSize.ratio`).
    public static func buttonsWidth(ratio: Double) -> Double {
        let squares = Double(squareButtonCount) * buttonAtBase * ratio
        let layout = Double(layoutSegmentCount) * layoutSegmentWidthAtBase * ratio
            + Double(layoutSegmentCount - 1) * layoutSegmentLine
        // Five items, four gaps between them.
        return squares + layout + Double(squareButtonCount) * spacing
    }

    /// Everything in one row but the search field and the hit counter: the
    /// side paddings, the traffic lights (not in full screen), the gap
    /// between the field and Refresh, and the buttons.
    public static func oneRowWidthWithoutField(ratio: Double, isFullScreen: Bool) -> Double {
        2 * side + (isFullScreen ? 0 : trafficLightsWidth) + spacing + buttonsWidth(ratio: ratio)
    }

    /// The search field's width at text size 13 in a one-row header at the
    /// window's minimum width (`MainWindowMetrics.minimumWidth`) with the
    /// traffic lights: 73pt.
    public static let searchFieldMinimumAtBase: Double =
        MainWindowMetrics.minimumWidth - oneRowWidthWithoutField(ratio: 1, isFullScreen: false)

    /// The narrowest search field one row allows: `searchFieldMinimumAtBase`
    /// scaled by the text size.
    public static func searchFieldMinimum(textSize: TextSize) -> Double {
        searchFieldMinimumAtBase * textSize.ratio
    }

    /// The narrowest window content width that keeps the header in one row.
    /// The hit counter does not count: the row must not wrap or unwrap when
    /// the counter comes or goes; while it shows in one row, the field
    /// gets shorter by it.
    public static func oneRowMinimumWidth(textSize: TextSize, isFullScreen: Bool) -> Double {
        oneRowWidthWithoutField(ratio: textSize.ratio, isFullScreen: isFullScreen) + searchFieldMinimum(textSize: textSize)
    }

    /// Whether the window header takes two rows at `windowWidth` (the
    /// window's content width).
    public static func isTwoRows(windowWidth: Double, textSize: TextSize, isFullScreen: Bool) -> Bool {
        windowWidth < oneRowMinimumWidth(textSize: textSize, isFullScreen: isFullScreen)
    }
}
