import Foundation
import ShiibarCcCore
@testable import ShiibarCcApp

/// Pane setups for model tests (DESIGN.md §4.5 "pane layout" / "bottom
/// pane").
extension UserDefaults {
    /// Both surfaces start in the bottom layout with the pane minimized:
    /// the list alone, no conversation on screen (nothing loads on a row
    /// click).
    func startWithTheListOnly() {
        set(PaneLayout.bottom.rawValue, forKey: MainSurfaceDefaultsKeys.paneLayout)
        set(PaneSize.minimized.rawValue, forKey: MainSurfaceDefaultsKeys.bottomPaneSize)
    }
}

@MainActor
extension MainSurfaceModel {
    /// Type `text` into the search field and press Enter (§4.6 "search
    /// field": typing alone never searches).
    func searchFor(_ text: String) {
        query = text
        submitSearch()
    }

    /// Minimize the bottom pane the way a band drag released at the bottom
    /// does.
    func minimizeBottomPane() {
        paneBandReleased(height: 0, area: 600, minimumHeight: 50)
    }

    /// The window in the bottom layout with the pane minimized: the list
    /// alone.
    func showTheWindowListOnly() {
        layoutClicked(.bottom)
        minimizeBottomPane()
    }

    /// Select `key` (skipped when it is already selected, where a click
    /// would deselect it) and open the minimized bottom pane with a band
    /// click: the conversation shows under the list.
    func showPane(_ key: UnifiedRowKey) {
        if list.selection?.key != key {
            rowClicked(key)
        }
        paneBandClicked()
    }
}
