import CoreGraphics
import ShiibarCcCore
import XCTest
@testable import ShiibarCcApp

/// The scaled dimensions at text size 13 are window-design.html's values
/// (DESIGN.md §4.5 "text size"), and every one follows the ratio.
final class SurfaceScaleTests: XCTestCase {
    private static let valuesAtBase: [(String, KeyPath<SurfaceScale, CGFloat>, CGFloat)] = [
        ("headerTop", \.headerTop, 10),
        ("headerBottom", \.headerBottom, 8),
        ("searchFieldHeight", \.searchFieldHeight, 28),
        ("headerButton", \.headerButton, 24),
        ("headerIcon", \.headerIcon, 15),
        ("headerIconLine", \.headerIconLine, 1.4),
        ("pinIconLine", \.pinIconLine, 1.2),
        ("menuChevronLine", \.menuChevronLine, 1.6),
        ("headerRowHeight", \.headerRowHeight, 28),
        ("searchFieldFont", \.searchFieldFont, 12),
        ("searchIcon", \.searchIcon, 13),
        ("searchIconLine", \.searchIconLine, 1.4),
        ("searchClearButton", \.searchClearButton, 12),
        ("listNoteFont", \.listNoteFont, 12),
        ("emptyStateVertical", \.emptyStateVertical, 8),
        ("hiddenRowsVertical", \.hiddenRowsVertical, 6),
        ("listBottom", \.listBottom, 8),
        ("sectionTitleFont", \.sectionTitleFont, 12),
        ("sectionCountFont", \.sectionCountFont, 11),
        ("sectionBandContentHeight", \.sectionBandContentHeight, 28),
        ("subHeadingTop", \.subHeadingTop, 6),
        ("subHeadingBottom", \.subHeadingBottom, 4),
        ("subHeadingVertical", \.subHeadingVertical, 4),
        ("sectionChevronBox", \.sectionChevronBox, 14),
        ("sectionChevronIcon", \.sectionChevronIcon, 12),
        ("sectionChevronLine", \.sectionChevronLine, 1.8),
        ("runningMark", \.runningMark, 7),
        ("refusalTipFont", \.refusalTipFont, 12),
        ("refusalTipVertical", \.refusalTipVertical, 4),
        ("rowSymbolColumn", \.rowSymbolColumn, 28),
        ("rowSymbol", \.rowSymbol, 20),
        ("rowSymbolTop", \.rowSymbolTop, 1),
        ("star", \.star, 16),
        ("moreButtonIcon", \.moreButtonIcon, 16),
        ("starFilledLine", \.starFilledLine, 0.7),
        ("starOutlineLine", \.starOutlineLine, 1.1),
        ("rowTitleFont", \.rowTitleFont, 13),
        ("rowLabelFont", \.rowLabelFont, 11),
        ("rowPromptFont", \.rowPromptFont, 11),
        ("rowLabelTitleSpacing", \.rowLabelTitleSpacing, 1),
        ("rowTitlePromptSpacing", \.rowTitlePromptSpacing, 4),
        ("rowTitleHeight", \.rowTitleHeight, 17.55),
        ("rowLabelHeight", \.rowLabelHeight, 15.95),
        ("rowPromptHeight", \.rowPromptHeight, 15.95),
        ("rowTop", \.rowTop, 8),
        ("rowBottom", \.rowBottom, 9),
        ("statusLineFont", \.statusLineFont, 12),
        ("messageLineFont", \.messageLineFont, 11),
        ("statusLineTop", \.statusLineTop, 7),
        ("panelStatusBottom", \.panelStatusBottom, 7),
        ("footerHintsTop", \.footerHintsTop, 7),
        ("unsearchedMarkFont", \.unsearchedMarkFont, 10.5),
        ("unsearchedMarkVerticalPadding", \.unsearchedMarkVerticalPadding, 2),
        ("unsearchedMarkHorizontalPadding", \.unsearchedMarkHorizontalPadding, 4),
        ("resultsLineFont", \.resultsLineFont, 11),
        ("resultsLineSide", \.resultsLineSide, 12),
        ("resultsLineBottom", \.resultsLineBottom, 8),
        ("footerHintsBottom", \.footerHintsBottom, 9),
        ("keyChipFont", \.keyChipFont, 10.5),
        ("keyChipVertical", \.keyChipVertical, 1),
        ("keyLabelFont", \.keyLabelFont, 11),
        ("panelTop", \.panelTop, 9),
        ("panelBottom", \.panelBottom, 10),
        ("panelButtonFont", \.panelButtonFont, 13),
        ("primaryButtonMinWidth", \.primaryButtonMinWidth, 84),
        ("primaryButtonVertical", \.primaryButtonVertical, 5),
        ("branchButtonVertical", \.branchButtonVertical, 4),
        ("paneTitleColumnFont", \.paneTitleColumnFont, 15),
        ("paneTitleBottomFont", \.paneTitleBottomFont, 13.5),
        ("paneLabelFont", \.paneLabelFont, 11),
        ("paneTitleSpacing", \.paneTitleSpacing, 1),
        ("paneHeaderTopColumn", \.paneHeaderTopColumn, 11),
        ("paneHeaderBottom", \.paneHeaderBottom, 8),
        ("paneTitleBlockHeight", \.paneTitleBlockHeight, 32),
        ("bottomPaneTitleTop", \.bottomPaneTitleTop, 7),
        ("bottomPaneTitleBottom", \.bottomPaneTitleBottom, 8),
        ("bottomPaneTitleContentHeight", \.bottomPaneTitleContentHeight, 32),
        ("layoutSegmentWidth", \.layoutSegmentWidth, 26),
        ("layoutSegmentHeight", \.layoutSegmentHeight, 22),
        ("layoutIcon", \.layoutIcon, 13),
        ("layoutIconLine", \.layoutIconLine, 1.5),
        ("findBarFont", \.findBarFont, 11),
        ("paneMatchRowVertical", \.paneMatchRowVertical, 4),
        ("centeredLineFont", \.centeredLineFont, 12),
    ]

    func testValuesAtThirteen() {
        for (name, path, value) in Self.valuesAtBase {
            XCTAssertEqual(SurfaceScale.base[keyPath: path], value, accuracy: 1e-9, name)
        }
    }

    func testEveryValueFollowsTheRatioUnrounded() {
        for ratio: CGFloat in [9.0 / 13.0, 18.0 / 13.0] {
            let scale = SurfaceScale(ratio: ratio)
            for (name, path, value) in Self.valuesAtBase {
                XCTAssertEqual(scale[keyPath: path], value * ratio, accuracy: 1e-9, "\(name) at \(ratio * 13)")
            }
        }
    }

    /// §9 "match row": the content is 20 at 13 and follows the text size,
    /// but never gets lower than the OS-drawn ‹ › control (20, fixed), so
    /// the row's height is the same with and without the control.
    func testTheMatchRowContentHeight() {
        XCTAssertEqual(SurfaceScale.base.paneMatchRowContentHeight, 20)
        XCTAssertEqual(SurfaceScale(ratio: 18.0 / 13.0).paneMatchRowContentHeight, 20 * 18 / 13, accuracy: 1e-9)
        XCTAssertEqual(SurfaceScale(ratio: 9.0 / 13.0).paneMatchRowContentHeight, 20, "never below the control")
    }

    /// §4.5 "bottom pane": the match row shows from the height of the
    /// title row plus the match row (29 at 13) up, at every text size; the
    /// lowest normal step (the title row alone) leaves it out.
    func testTheBottomPaneMatchRowThreshold() {
        XCTAssertEqual(SurfaceScale.base.paneMatchRowHeight, 29)
        for points in Self.textSizes {
            let scale = SurfaceScale(ratio: points / 13)
            let threshold = scale.bottomPaneTitleRowHeight + scale.paneMatchRowHeight
            XCTAssertTrue(scale.bottomPaneFitsMatchRow(paneHeight: threshold), "\(points)")
            XCTAssertTrue(scale.bottomPaneFitsMatchRow(paneHeight: threshold + 100), "\(points)")
            XCTAssertFalse(scale.bottomPaneFitsMatchRow(paneHeight: threshold - 0.5), "\(points)")
            XCTAssertFalse(scale.bottomPaneFitsMatchRow(paneHeight: scale.bottomPaneTitleRowHeight), "\(points)")
        }
    }

    private static let textSizes: [CGFloat] = [9, 13, 18]

    /// window-design.html "collapsing sections and the row drag": two
    /// neighbors are apart by the larger of the upper one's space below and
    /// the lower one's space above — bands 8 / 8 at every text size (§9),
    /// Starred and Recent headings 6 / 4 following the text size, frames,
    /// the `N more` line and the Archive view's line none — and a band that
    /// is the list's first element has no space above it (§4.5).
    func testTheSpaceBetweenBlocks() {
        func heading(_ heading: ListHeading, _ style: ListHeadingStyle) -> ListBlock {
            .heading(ListHeadingModel(heading: heading, style: style, countText: nil))
        }
        let frame = ListBlock.frame(ListFrameModel(id: .starred, rows: []))
        func gaps(_ blocks: [ListBlock], _ scale: SurfaceScale) -> [CGFloat] {
            blocks.indices.map { ListBlockSpacing.gap(before: $0, in: blocks, scale: scale) }
        }
        for points in Self.textSizes {
            let scale = SurfaceScale(ratio: points / 13)
            let r = scale.ratio
            let open: [ListBlock] = [
                heading(.running, .band), frame, heading(.history, .band), heading(.starred, .sub), frame,
                heading(.recent, .sub), frame, .moreLine("1 more"),
            ]
            let expected: [CGFloat] = [0, 8, 8, max(8, 6 * r), 4 * r, 6 * r, 4 * r, 0]
            for (index, (gap, value)) in zip(gaps(open, scale), expected).enumerated() {
                XCTAssertEqual(gap, value, accuracy: 1e-9, "\(points): block \(index)")
            }
            let closed: [ListBlock] = [heading(.running, .band), heading(.history, .band), heading(.starred, .sub),
                                       heading(.recent, .sub)]
            for (gap, value) in zip(gaps(closed, scale), [0, 8, max(8, 6 * r), 6 * r]) {
                XCTAssertEqual(gap, value, accuracy: 1e-9, "\(points): closed headings")
            }
            let searching: [ListBlock] = [frame, .moreLine("1 more")]
            XCTAssertEqual(gaps(searching, scale), [0, 0], "\(points): searching, the frame first with no heading")
            let archive: [ListBlock] = [.archiveHeading(ArchiveHeadingModel(countText: "3")), frame, .moreLine("1 more")]
            XCTAssertEqual(gaps(archive, scale), [0, 8, 0], "\(points): the Archive view")
            let archiveEmpty: [ListBlock] = [.archiveHeading(ArchiveHeadingModel(countText: "0")), .emptyLine("x")]
            XCTAssertEqual(gaps(archiveEmpty, scale), [0, 8], "\(points): the Archive view's line")
        }
        // A first element that is no band keeps its own space above.
        XCTAssertEqual(ListBlockSpacing.gap(before: 0, in: [heading(.starred, .sub)], scale: .base), 6)
    }

    /// §9: the band is 30pt at 13, its two 1pt lines included; only the
    /// part between the lines follows the text size.
    func testBandHeightAtEachTextSize() {
        for points in Self.textSizes {
            let scale = SurfaceScale(ratio: points / 13)
            XCTAssertEqual(scale.sectionBandHeight, 28 * points / 13 + 2, accuracy: 1e-9, "\(points)")
        }
        XCTAssertEqual(SurfaceScale.base.sectionBandHeight, 30)
        XCTAssertEqual(SurfaceMetrics.sectionBandLine, 1)
        XCTAssertEqual(SurfaceMetrics.sectionBandGap, 8)
    }

    /// §4.5: in the right layout the first band draws no top line (the
    /// line under the header row is the boundary); every other band does,
    /// and in the bottom layout the first band's top line is the boundary.
    func testTheFirstBandDrawsNoTopLineInTheRightLayout() {
        XCTAssertFalse(ListBlockSpacing.drawsBandTopLine(at: 0, layout: .right))
        XCTAssertTrue(ListBlockSpacing.drawsBandTopLine(at: 2, layout: .right))
        XCTAssertTrue(ListBlockSpacing.drawsBandTopLine(at: 0, layout: .bottom))
        XCTAssertTrue(ListBlockSpacing.drawsBandTopLine(at: 2, layout: .bottom))
    }

    /// window-design.html: the band's name starts where the rows' text does
    /// and its chevron ends where the rows' symbol-and-time column does; the
    /// text-and-line heading has the same two places from the frames' edges.
    func testHeadingInsetsLineUpWithTheRows() {
        XCTAssertEqual(SurfaceMetrics.listSide, 10)
        XCTAssertEqual(SurfaceMetrics.sectionBandLeading, 22)
        XCTAssertEqual(SurfaceMetrics.sectionBandTrailing, 19)
        XCTAssertEqual(SurfaceMetrics.subHeadingLeading, 12)
        XCTAssertEqual(SurfaceMetrics.subHeadingTrailing, 9)
        XCTAssertEqual(SurfaceMetrics.sectionBandLeading,
                       SurfaceMetrics.listSide + SurfaceMetrics.rowFrameBorder + SurfaceMetrics.rowLeading)
        XCTAssertEqual(SurfaceMetrics.sectionBandTrailing,
                       SurfaceMetrics.listSide + SurfaceMetrics.rowFrameBorder + SurfaceMetrics.rowTrailing)
        XCTAssertEqual(SurfaceMetrics.sectionBandLeading - SurfaceMetrics.listSide, SurfaceMetrics.subHeadingLeading)
        XCTAssertEqual(SurfaceMetrics.sectionBandTrailing - SurfaceMetrics.listSide, SurfaceMetrics.subHeadingTrailing)
    }

    /// §9: the symbol-and-time column's smallest width — one box (the
    /// Archive view's rows) 28pt at 13; Running rows (star + status symbol)
    /// and the normal list's History rows (star + more button), 4pt apart,
    /// the gap fixed, 44pt at 13.
    func testSymbolColumnWidthAtEachTextSize() {
        for points in Self.textSizes {
            let scale = SurfaceScale(ratio: points / 13)
            let r = points / 13
            XCTAssertEqual(scale.rowSymbolColumnWidth(boxCount: 1), 28 * r, accuracy: 1e-9, "\(points): one box")
            XCTAssertEqual(scale.rowSymbolColumnWidth(boxCount: 2), 40 * r + 4, accuracy: 1e-9, "\(points): two boxes")
            XCTAssertEqual(scale.rowSymbol, 20 * r, accuracy: 1e-9)
        }
        XCTAssertEqual(SurfaceScale.base.rowSymbolColumnWidth(boxCount: 2), 44)
        XCTAssertEqual(SurfaceMetrics.rowSymbolBoxSpacing, 4)
        let running = RowColumnSymbol.status(.idle, unreviewed: false, star: .starrable)
        XCTAssertEqual(running.boxes, [.star, .status], "the status symbol at the right end, the star left of it")
        XCTAssertEqual(RowColumnSymbol.star(isStarred: false).boxes, [.star, .moreButton],
                       "the more button at the right end, where a Running row's status symbol sits")
        XCTAssertEqual(RowColumnSymbol.moreButtonOnly.boxes, [.moreButton])
    }

    /// window-design.html "implementation notes": the light list ground is
    /// the control background with 10% system gray; the band's gray is 0.12
    /// on light and 0.08 on dark; the dark row frame is white at 0.10.
    func testListAndBandColorRules() {
        XCTAssertEqual(SurfaceColors.lightListGrayFraction, 0.10)
        XCTAssertEqual(SurfaceColors.sectionBandOpacity(dark: false), 0.12)
        XCTAssertEqual(SurfaceColors.sectionBandOpacity(dark: true), 0.08)
        XCTAssertEqual(SurfaceColors.darkCardWhiteOpacity, 0.10)
    }

    func testFixedValues() {
        XCTAssertEqual(SurfaceMetrics.rowLeading, 11)
        XCTAssertEqual(SurfaceMetrics.rowTrailing, 8)
        XCTAssertEqual(SurfaceMetrics.rowColumnSpacing, 8, "`.row` gap")
        XCTAssertEqual(SurfaceMetrics.headerSide, 10)
        XCTAssertEqual(SurfaceMetrics.windowTrafficLightCenter, 26)
        XCTAssertEqual(SurfaceMetrics.trafficLightsWidth, 78)
        XCTAssertEqual(SurfaceMetrics.headerSpacing, 8, "`.hrow` gap")
        XCTAssertEqual(SurfaceMetrics.windowHeaderMinimumPadding, 6)
    }

    /// The search field is 28pt at 13 and follows the text size.
    func testSearchFieldHeightAtEachTextSize() {
        for points in [9.0, 13.0, 18.0] {
            XCTAssertEqual(SurfaceScale(ratio: CGFloat(points / 13)).searchFieldHeight, CGFloat(28 * points / 13),
                           accuracy: 1e-9, "\(points)")
        }
        XCTAssertEqual(SurfaceScale(ratio: 9.0 / 13.0).searchFieldHeight, 252.0 / 13.0, accuracy: 1e-9)
    }

    /// The window header row (search field and buttons, both scaled) is
    /// centered on the traffic lights with equal space above and below:
    /// 52pt in all at every text size here, since the row stays under
    /// 52 − 2 × 6.
    func testWindowHeaderIsSymmetricAboutTheTrafficLights() {
        let cases: [(Double, CGFloat)] = [(9, 26 - 14 * 9 / 13), (13, 12), (18, 26 - 14 * 18 / 13)]
        for (points, padding) in cases {
            let scale = SurfaceScale(ratio: CGFloat(points / 13))
            XCTAssertEqual(scale.headerRowHeight, max(scale.searchFieldHeight, scale.headerButton), "\(points)")
            XCTAssertEqual(scale.windowHeaderPadding, padding, accuracy: 1e-9, "\(points)")
            XCTAssertEqual(scale.windowHeaderPadding + scale.headerRowHeight / 2, 26, accuracy: 1e-9,
                           "\(points): centered on the traffic lights")
            XCTAssertEqual(2 * scale.windowHeaderPadding + scale.headerRowHeight, 52, accuracy: 1e-9,
                           "\(points): 52pt header")
        }
    }

    /// The bottom pane's title row: 7pt + the 32pt title block + 8pt + its
    /// 1pt line at 13; the line stays 1pt at every text size.
    func testBottomPaneTitleRowHeight() {
        XCTAssertEqual(SurfaceScale.base.bottomPaneTitleRowHeight, 48)
        let large = SurfaceScale(ratio: 18.0 / 13.0)
        XCTAssertEqual(large.bottomPaneTitleRowHeight, 47 * 18.0 / 13.0 + 1, accuracy: 1e-9)
    }

    /// The title row's content is as tall as the two text lines or the step
    /// control (the layout control's 22pt segments at 13), whichever is
    /// taller, at every text size.
    func testBottomPaneTitleContentFitsTheStepControl() {
        for points in TextSize.minimum...TextSize.maximum {
            let scale = SurfaceScale(ratio: CGFloat(TextSize(clamping: points).ratio))
            XCTAssertEqual(scale.bottomPaneTitleContentHeight,
                           max(scale.paneTitleBlockHeight, scale.layoutSegmentHeight), accuracy: 1e-9, "\(points)")
        }
    }

    /// A two-row window header: the first row as tall as a one-row header's
    /// row and the same space above it (still centered on the traffic
    /// lights), the same space again between the rows, the search field,
    /// and `.hrow` bottom padding below it.
    func testWindowHeaderTwoRows() {
        for points in Self.textSizes {
            let scale = SurfaceScale(ratio: points / 13)
            XCTAssertEqual(scale.windowHeaderTwoRowsHeight,
                           scale.headerRowHeight + scale.windowHeaderPadding + scale.searchFieldHeight, "\(points)")
            XCTAssertEqual(scale.windowHeaderSecondRowBottom, 8 * points / 13, accuracy: 1e-9, "\(points)")
        }
    }

    func testWindowHeaderPaddingRule() {
        XCTAssertEqual(SurfaceScale.windowHeaderPadding(contentHeight: 28), 12)
        XCTAssertEqual(SurfaceScale.windowHeaderPadding(contentHeight: 40), 6, "exactly the minimum")
        XCTAssertEqual(SurfaceScale.windowHeaderPadding(contentHeight: 50), 6, "taller: the minimum, the header grows")
    }
}
