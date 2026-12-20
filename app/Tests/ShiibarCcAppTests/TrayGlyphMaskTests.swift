import AppKit
import ShiibarCcCore
import XCTest
@testable import ShiibarCcApp

/// The emblem glyph is laid out as text once per glyph and scale, and the
/// tray drawn through the cached mask has the same pixels as the tray with
/// the glyph drawn directly as text (`TrayGlyphMaskCache`).
final class TrayGlyphMaskTests: XCTestCase {
    private static let dotColors: [ResolvedRGBA] = [
        ResolvedRGBA(red: 1, green: 0.58, blue: 0, alpha: 1),
        ResolvedRGBA(red: 0, green: 0.53, blue: 1, alpha: 1),
    ]

    func testMaskIsBuiltOncePerGlyphAndScale() throws {
        let cache = TrayGlyphMaskCache()
        let first = try XCTUnwrap(cache.mask(for: .star, scale: 2, color: .black))
        XCTAssertEqual(cache.buildCount, 1)
        let again = try XCTUnwrap(cache.mask(for: .star, scale: 2, color: .black))
        XCTAssertEqual(cache.buildCount, 1, "a repeated request builds nothing")
        XCTAssertTrue(first.image === again.image, "the same mask is returned for the same key")

        _ = cache.mask(for: .waitingBang, scale: 2, color: .black)
        XCTAssertEqual(cache.buildCount, 2, "another glyph is another key")
        _ = cache.mask(for: .star, scale: 1, color: .black)
        XCTAssertEqual(cache.buildCount, 3, "another scale is another key")
        _ = cache.mask(for: .star, scale: 1, color: .black)
        _ = cache.mask(for: .waitingBang, scale: 2, color: .black)
        XCTAssertEqual(cache.buildCount, 3)

        _ = cache.mask(for: .star, scale: 2, color: .black.withAlphaComponent(0.45))
        XCTAssertEqual(cache.buildCount, 3, "the alpha of the color is not part of the key")
        _ = cache.mask(for: .star, scale: 2, color: .white)
        XCTAssertEqual(cache.buildCount, 4, "another color is another key")
    }

    /// A build that fails before any text layout (here: no usable scale)
    /// is not remembered, so the next draw tries again.
    func testFailureBeforeTextLayoutIsRetried() {
        let cache = TrayGlyphMaskCache()
        XCTAssertNil(cache.mask(for: .star, scale: 0, color: .black))
        XCTAssertNil(cache.mask(for: .star, scale: 0, color: .black))
        XCTAssertEqual(cache.buildCount, 2)
    }

    func testMaskCoversTheCanvasAtTheDevicePixelGrid() throws {
        for scale in [CGFloat(1), 2] {
            let mask = try XCTUnwrap(TrayGlyphMaskCache().mask(for: .star, scale: scale, color: .black))
            XCTAssertEqual(mask.image.width, Int((TrayIconMetrics.canvasWidth * scale).rounded(.up)))
            XCTAssertEqual(mask.image.height, Int((TrayIconMetrics.canvasHeight * scale).rounded(.up)))
            XCTAssertEqual(mask.rect.width * scale, CGFloat(mask.image.width), accuracy: 1e-9)
        }
    }

    func testDeviceScaleComesFromTheContextTransform() throws {
        for scale in [CGFloat(1), 2, 3] {
            let context = try XCTUnwrap(Self.bitmapContext(scale: scale))
            XCTAssertEqual(TrayGlyphMaskCache.deviceScale(of: context), scale, accuracy: 1e-9)
        }
    }

    /// A drawing handler run by AppKit for a 1x or 2x destination sees
    /// that scale in its context, so the tray picks the matching mask.
    func testImageDrawingHandlerSeesTheDestinationScale() throws {
        for scale in [CGFloat(1), 2] {
            var seen: CGFloat?
            let image = NSImage(size: NSSize(width: 10, height: 10), flipped: false) { _ in
                if let context = NSGraphicsContext.current?.cgContext {
                    seen = TrayGlyphMaskCache.deviceScale(of: context)
                }
                return true
            }
            _ = Self.pixels(scale: scale) { image.draw(in: NSRect(x: 0, y: 0, width: 10, height: 10)) }
            XCTAssertEqual(try XCTUnwrap(seen), scale, accuracy: 1e-9)
        }
    }

    /// Every tray variant, at 1x and 2x: the mask drawing equals the direct
    /// text drawing pixel for pixel.
    func testMaskDrawingMatchesDirectTextDrawing() throws {
        var variants: [(TrayIconState, Bool, ResolvedRGBA?)] = []
        for glyph in [TrayGlyph.none, .idle, .working, .waiting] {
            for dim in [Rollup.normalDim, Rollup.idleDim, Rollup.noAgentsDim] {
                variants.append((TrayIconState(glyph: glyph, dim: dim, dot: nil), false, nil))
                for dark in [false, true] {
                    for dotColor in Self.dotColors {
                        variants.append((TrayIconState(glyph: glyph, dim: dim, dot: .waiting), dark, dotColor))
                    }
                }
            }
        }
        for scale in [CGFloat(1), 2] {
            for (state, dark, dotColor) in variants {
                let ours = try XCTUnwrap(Self.pixels(scale: scale) {
                    TrayIconRenderer.draw(state: state, darkMenuBar: dark, dotColor: dotColor)
                })
                let reference = try XCTUnwrap(Self.pixels(scale: scale) {
                    TrayIconRenderer.draw(
                        state: state, darkMenuBar: dark, dotColor: dotColor,
                        drawEmblem: Self.drawTextDirectly)
                })
                XCTAssertEqual(
                    Self.maxDifference(ours, reference), 0,
                    "\(state) dark=\(dark) dot=\(String(describing: dotColor)) scale=\(scale)")
            }
        }
    }

    /// The image the status item gets, drawn as an image into 1x and 2x
    /// contexts (AppKit picks the scale for the drawing handler), equals an
    /// image drawn with the glyph as text.
    func testRenderedImageMatchesTextDrawingImage() throws {
        let canvas = NSRect(x: 0, y: 0, width: TrayIconMetrics.canvasWidth, height: TrayIconMetrics.canvasHeight)
        let cases: [(TrayIconState, Bool, ResolvedRGBA?)] = [
            (TrayIconState(glyph: .waiting, dim: Rollup.normalDim, dot: nil), false, nil),
            (TrayIconState(glyph: .working, dim: Rollup.normalDim, dot: .unreviewed), true, Self.dotColors[1]),
            (TrayIconState(glyph: .idle, dim: Rollup.idleDim, dot: .waiting), false, Self.dotColors[0]),
        ]
        for scale in [CGFloat(1), 2] {
            for (state, dark, dotColor) in cases {
                let image = TrayIconRenderer.render(state: state, darkMenuBar: dark, dotColor: dotColor)
                let reference = NSImage(size: canvas.size, flipped: false) { _ in
                    TrayIconRenderer.draw(
                        state: state, darkMenuBar: dark, dotColor: dotColor, drawEmblem: Self.drawTextDirectly)
                    return true
                }
                reference.isTemplate = image.isTemplate
                let ours = try XCTUnwrap(Self.pixels(scale: scale) { image.draw(in: canvas) })
                let theirs = try XCTUnwrap(Self.pixels(scale: scale) { reference.draw(in: canvas) })
                XCTAssertEqual(Self.maxDifference(ours, theirs), 0, "\(state) dark=\(dark) scale=\(scale)")
            }
        }
    }

    /// The tray's glyph drawing before the mask cache: lays out and draws
    /// the glyph as text on every call.
    private static func drawTextDirectly(_ glyph: TrayEmblemGlyph, color: NSColor) {
        let attributes: [NSAttributedString.Key: Any] = [
            .font: NSFont.monospacedSystemFont(ofSize: glyph.fontSize, weight: glyph.weight),
            .foregroundColor: color,
        ]
        let string = NSAttributedString(string: glyph.text, attributes: attributes)
        let bounds = string.size()
        let center = TrayIconMetrics.emblemCenter
        string.draw(at: NSPoint(x: center.x - bounds.width / 2, y: center.y - bounds.height / 2))
    }

    private static func bitmapContext(scale: CGFloat) -> CGContext? {
        let width = Int((TrayIconMetrics.canvasWidth * scale).rounded(.up))
        let height = Int((TrayIconMetrics.canvasHeight * scale).rounded(.up))
        guard let context = CGContext(
            data: nil, width: width, height: height, bitsPerComponent: 8, bytesPerRow: width * 4,
            space: CGColorSpace(name: CGColorSpace.sRGB)!, bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
        ) else { return nil }
        context.scaleBy(x: scale, y: scale)
        return context
    }

    private static func pixels(scale: CGFloat, _ draw: () -> Void) -> [UInt8]? {
        guard let context = bitmapContext(scale: scale) else { return nil }
        NSGraphicsContext.saveGraphicsState()
        NSGraphicsContext.current = NSGraphicsContext(cgContext: context, flipped: false)
        draw()
        NSGraphicsContext.restoreGraphicsState()
        guard let data = context.data else { return nil }
        return Array(UnsafeBufferPointer(start: data.assumingMemoryBound(to: UInt8.self), count: context.bytesPerRow * context.height))
    }

    private static func maxDifference(_ a: [UInt8], _ b: [UInt8]) -> Int {
        guard a.count == b.count else { return Int.max }
        return zip(a, b).map { abs(Int($0) - Int($1)) }.max() ?? 0
    }
}
