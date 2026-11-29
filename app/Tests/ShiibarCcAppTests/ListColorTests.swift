import AppKit
import ShiibarCcCore
import SwiftUI
import XCTest
@testable import ShiibarCcApp

/// The list's colors resolved in the light and the dark appearance
/// (window-design.html "implementation notes": the rule for the list
/// ground, the row frames' ground and the bands' ground). No window is
/// shown.
@MainActor
final class ListColorTests: XCTestCase {
    private func resolved(_ color: NSColor, _ name: NSAppearance.Name) -> NSColor? {
        var result: NSColor?
        NSAppearance(named: name)?.performAsCurrentDrawingAppearance {
            result = color.usingColorSpace(.sRGB)
        }
        return result
    }

    private func assertSameColor(_ a: NSColor?, _ b: NSColor?, _ message: String, file: StaticString = #filePath, line: UInt = #line) {
        guard let a, let b else { return XCTFail("unresolved: \(message)", file: file, line: line) }
        for (x, y) in [(a.redComponent, b.redComponent), (a.greenComponent, b.greenComponent),
                       (a.blueComponent, b.blueComponent), (a.alphaComponent, b.alphaComponent)] {
            XCTAssertEqual(x, y, accuracy: 0.002, message, file: file, line: line)
        }
    }

    /// The colors as resolved in each appearance: the list ground (light:
    /// control background + 10% system gray; dark: window background + 30%
    /// black), the row frame (light: control background; dark: white at
    /// 0.10), the band (system gray at 0.12 light / 0.08 dark).
    func testResolvedListFrameAndBandColorsInLightAndDark() {
        for (name, dark) in [(NSAppearance.Name.aqua, false), (.darkAqua, true)] {
            let expectedList: NSColor? = dark
                ? resolved(NSColor.windowBackgroundColor, name)?.blended(withFraction: 0.3, of: .black)
                : resolved(NSColor.controlBackgroundColor, name)?.blended(withFraction: 0.10, of: resolved(.systemGray, name) ?? .gray)
            assertSameColor(resolved(SurfaceColors.listBackgroundNSColor, name), expectedList?.usingColorSpace(.sRGB), "list ground \(name)")
            let expectedCard: NSColor? = dark
                ? NSColor.white.withAlphaComponent(0.10).usingColorSpace(.sRGB)
                : resolved(NSColor.controlBackgroundColor, name)
            assertSameColor(resolved(SurfaceColors.cardNSColor, name), expectedCard, "card \(name)")
            let band = NSColor(SurfaceColors.sectionBand)
            assertSameColor(resolved(band, name), resolved(NSColor.systemGray, name)?.withAlphaComponent(dark ? 0.08 : 0.12),
                            "band \(name)")
        }
    }

    /// The card's border (black at 0.20 on light, white at 0.24 on dark),
    /// the selected card's ground (the label color at 0.06, resolved for
    /// each appearance), the drop-target heading's ground (the label color
    /// at 0.10), a toggle's ON ground (system gray at 0.32) and an icon
    /// button's hover ground (system gray at 0.16) (DESIGN.md §4.5,
    /// window-design.html "implementation notes").
    func testFrameBorderSelectionAndToggleColorsInLightAndDark() {
        for (name, dark) in [(NSAppearance.Name.aqua, false), (.darkAqua, true)] {
            let expectedBorder = dark
                ? NSColor.white.withAlphaComponent(0.24).usingColorSpace(.sRGB)
                : NSColor.black.withAlphaComponent(0.20).usingColorSpace(.sRGB)
            assertSameColor(resolved(SurfaceColors.cardBorderNSColor, name), expectedBorder, "card border \(name)")
            assertSameColor(resolved(SurfaceColors.selectionNSColor, name),
                            resolved(.labelColor, name)?.withAlphaComponent(0.06), "selection \(name)")
            assertSameColor(resolved(SurfaceColors.dropTargetNSColor, name),
                            resolved(.labelColor, name)?.withAlphaComponent(0.10), "drop target \(name)")
            assertSameColor(resolved(SurfaceColors.iconButtonHoverNSColor, name),
                            resolved(.systemGray, name)?.withAlphaComponent(0.16), "icon button hover \(name)")
            assertSameColor(resolved(SurfaceColors.toggleOnGroundNSColor, name),
                            resolved(.systemGray, name)?.withAlphaComponent(0.32), "toggle on \(name)")
            assertSameColor(resolved(SurfaceColors.lineNSColor, name), resolved(.separatorColor, name), "line \(name)")
        }
    }

    /// The selection ground follows the appearance it is drawn in: one
    /// color object resolves dark on light and light on dark (a
    /// `withAlphaComponent` on the catalog label color would keep the
    /// appearance it was made in).
    func testSelectionGroundFollowsTheAppearance() throws {
        let light = try XCTUnwrap(resolved(SurfaceColors.selectionNSColor, .aqua))
        let dark = try XCTUnwrap(resolved(SurfaceColors.selectionNSColor, .darkAqua))
        XCTAssertLessThan(light.redComponent, 0.5)
        XCTAssertGreaterThan(dark.redComponent, 0.5)
    }

    /// The popover paints its arrow (its whole ground) with the list
    /// ground's color, in both appearances.
    func testPopoverArrowUsesTheListGround() throws {
        for name in [NSAppearance.Name.aqua, .darkAqua] {
            let view = PopoverBackgroundView(frame: NSRect(x: 0, y: 0, width: 10, height: 10))
            view.appearance = NSAppearance(named: name)
            var ground: CGColor?
            view.effectiveAppearance.performAsCurrentDrawingAppearance {
                view.updateLayer()
                ground = view.layer?.backgroundColor
            }
            let groundColor = try XCTUnwrap(ground.flatMap { NSColor(cgColor: $0) }).usingColorSpace(.sRGB)
            assertSameColor(groundColor, resolved(SurfaceColors.listBackgroundNSColor, name), "popover ground \(name)")
        }
    }
}
