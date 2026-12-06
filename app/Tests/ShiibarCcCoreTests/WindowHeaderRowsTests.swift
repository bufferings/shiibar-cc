import XCTest

@testable import ShiibarCcCore

/// The window header's one-or-two-row decision (DESIGN.md §4.5 "header
/// row"; `WindowHeaderRows`).
final class WindowHeaderRowsTests: XCTestCase {
    private func size(_ points: Int) -> TextSize { TextSize(clamping: points) }

    func testMetrics() {
        XCTAssertEqual(WindowHeaderRows.side, 10)
        XCTAssertEqual(WindowHeaderRows.spacing, 8)
        XCTAssertEqual(WindowHeaderRows.trafficLightsWidth, 78)
        XCTAssertEqual(WindowHeaderRows.buttonAtBase, 24)
        XCTAssertEqual(WindowHeaderRows.layoutSegmentWidthAtBase, 26)
        XCTAssertEqual(WindowHeaderRows.layoutSegmentLine, 1)
        // Four 24pt buttons, the 26 + 1 + 26 layout control, four gaps.
        XCTAssertEqual(WindowHeaderRows.buttonsWidth(ratio: 1), 4 * 24 + 53 + 4 * 8)
        // 10 + 78 + field + 8 + buttons + 10.
        XCTAssertEqual(WindowHeaderRows.oneRowWidthWithoutField(ratio: 1, isFullScreen: false), 287)
        XCTAssertEqual(WindowHeaderRows.oneRowWidthWithoutField(ratio: 1, isFullScreen: true), 209)
    }

    /// The field's minimum is its width at text size 13 in a 360pt window.
    func testSearchFieldMinimumIsTheFieldAtTheMinimumWindowAtThirteen() {
        XCTAssertEqual(WindowHeaderRows.searchFieldMinimumAtBase, 73)
        XCTAssertEqual(WindowHeaderRows.searchFieldMinimum(textSize: .default), 73)
        XCTAssertEqual(WindowHeaderRows.searchFieldMinimum(textSize: size(18)), 73 * 18 / 13, accuracy: 1e-9)
        XCTAssertEqual(WindowHeaderRows.searchFieldMinimum(textSize: size(9)), 73 * 9 / 13, accuracy: 1e-9)
    }

    /// 139 + 17pt per text size point with the traffic lights; 61 + 17 per
    /// point in full screen.
    func testOneRowMinimumWidths() {
        for points in TextSize.minimum...TextSize.maximum {
            XCTAssertEqual(WindowHeaderRows.oneRowMinimumWidth(textSize: size(points), isFullScreen: false),
                           139 + 17 * Double(points), accuracy: 1e-9, "\(points)")
            XCTAssertEqual(WindowHeaderRows.oneRowMinimumWidth(textSize: size(points), isFullScreen: true),
                           61 + 17 * Double(points), accuracy: 1e-9, "\(points) full screen")
        }
        XCTAssertEqual(WindowHeaderRows.oneRowMinimumWidth(textSize: size(9), isFullScreen: false), 292, accuracy: 1e-9)
        XCTAssertEqual(WindowHeaderRows.oneRowMinimumWidth(textSize: .default, isFullScreen: false), 360)
        XCTAssertEqual(WindowHeaderRows.oneRowMinimumWidth(textSize: size(18), isFullScreen: false), 445, accuracy: 1e-9)
    }

    func testTheMinimumWindowAtThirteenIsOneRow() {
        XCTAssertFalse(WindowHeaderRows.isTwoRows(
            windowWidth: MainWindowMetrics.minimumWidth, textSize: .default, isFullScreen: false))
    }

    func testTheMinimumWindowAtEighteenIsTwoRows() {
        XCTAssertTrue(WindowHeaderRows.isTwoRows(
            windowWidth: MainWindowMetrics.minimumWidth, textSize: size(18), isFullScreen: false))
    }

    func testAWideWindowAtEighteenIsOneRow() {
        for width in [MainWindowMetrics.rightLayoutMinimumWidth, 1200] {
            XCTAssertFalse(WindowHeaderRows.isTwoRows(windowWidth: width, textSize: size(18), isFullScreen: false),
                           "\(width)")
        }
    }

    func testTheMinimumWindowAtNineIsOneRow() {
        XCTAssertFalse(WindowHeaderRows.isTwoRows(
            windowWidth: MainWindowMetrics.minimumWidth, textSize: size(9), isFullScreen: false))
    }

    /// At the threshold the header is one row; any narrower, two.
    func testThresholdBoundaries() {
        for points in TextSize.minimum...TextSize.maximum {
            for fullScreen in [false, true] {
                let threshold = WindowHeaderRows.oneRowMinimumWidth(textSize: size(points), isFullScreen: fullScreen)
                let name = "\(points) full screen \(fullScreen)"
                XCTAssertFalse(WindowHeaderRows.isTwoRows(
                    windowWidth: threshold, textSize: size(points), isFullScreen: fullScreen), name)
                XCTAssertTrue(WindowHeaderRows.isTwoRows(
                    windowWidth: threshold - 0.5, textSize: size(points), isFullScreen: fullScreen), name)
                // One row leaves the field exactly its minimum at the threshold.
                XCTAssertEqual(threshold - WindowHeaderRows.oneRowWidthWithoutField(
                    ratio: size(points).ratio, isFullScreen: fullScreen),
                               WindowHeaderRows.searchFieldMinimum(textSize: size(points)), accuracy: 1e-9, name)
            }
        }
    }

    /// The right layout's 520pt minimum keeps one row at every text size;
    /// the bottom layout's 360pt minimum wraps above text size 13.
    func testTheLayoutMinimums() {
        for points in TextSize.minimum...TextSize.maximum {
            XCTAssertFalse(WindowHeaderRows.isTwoRows(
                windowWidth: MainWindowMetrics.minimumWidth(for: .right), textSize: size(points), isFullScreen: false),
                           "\(points)")
            XCTAssertEqual(WindowHeaderRows.isTwoRows(
                windowWidth: MainWindowMetrics.minimumWidth(for: .bottom), textSize: size(points), isFullScreen: false),
                           points > TextSize.base, "\(points)")
        }
    }

    /// Without the traffic lights the row has 78pt more for the field.
    func testFullScreenNeedsLessWidth() {
        XCTAssertFalse(WindowHeaderRows.isTwoRows(windowWidth: 400, textSize: size(18), isFullScreen: true))
        XCTAssertTrue(WindowHeaderRows.isTwoRows(windowWidth: 400, textSize: size(18), isFullScreen: false))
    }
}
