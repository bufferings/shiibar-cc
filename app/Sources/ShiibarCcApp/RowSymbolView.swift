// Running row status symbol, at the top of the row's symbol-and-time column
// (window-design.html "row parts",
// DESIGN.md §3.1/§4.5): dim static ✻ = idle / glyph-cycle spinner at full
// opacity = working (the Claude Code TUI's own · ✢ ✳ ✶ ✻ ✽ cycle — the
// "blinking Claude" counterpart of the still, dim idle ✻) / outlined speech
// bubble + bold "!" = waiting, in orange (`systemOrange`, whether reviewed
// or not — DESIGN.md §3.1). Working and idle carry no color. Unreviewed
// rows get a blue dot (fixed `systemBlue`, with a light halo, the same idea
// as the tray's dot) on the symbol's top-right shoulder; a waiting
// unreviewed row shows both. The same colors are used on a selected row
// (a pale accent or unemphasized ground). The glyph and path coordinates below come from
// window-design.html's 20-unit-box SVG symbols.
//
// `AgentStatus -> RowSymbolKind` selection is the pure, tested part
// (`RowSymbol` in ShiibarCcCore); this view is purely the drawing.

import AppKit
import ShiibarCcCore
import SwiftUI

struct RowSymbolView: View {
    let kind: RowSymbolKind
    let unreviewed: Bool
    /// Only `true` while the popover or the window is visible AND this row
    /// is `.working` (§4.5 "updates while visible" — callers gate this, this
    /// view just obeys it).
    var spinning: Bool = false
    var size: CGFloat = 20

    var body: some View {
        ZStack {
            symbolBody
                .frame(width: size, height: size)
            if unreviewed {
                unreviewedDot
                    .offset(x: size * 0.32, y: -size * 0.32)
            }
        }
        .frame(width: size, height: size)
    }

    @ViewBuilder
    private var symbolBody: some View {
        switch kind {
        case .idle:
            // Static, dim (mock: fill-opacity 0.5) — the "still Claude"
            // counterpart of the working glyph-cycle spinner.
            statusGlyph("\u{273B}\u{FE0E}")
                .foregroundStyle(Color.primary.opacity(0.5))
        case .waiting:
            ZStack {
                SpeechBubbleShape()
                    .stroke(Self.waitingColor, style: StrokeStyle(lineWidth: size * Self.waitingLineWidthRatio, lineJoin: .round))
                Text("!")
                    .font(.system(size: size * Self.waitingBangSizeRatio, weight: .heavy, design: .rounded))
                    .foregroundStyle(Self.waitingColor)
            }
        case .working:
            // Glyph-cycle spinner at full opacity, same frame size and
            // glyph size as the idle ✻. It is a Core Animation keyframe
            // animation on a layer (`WorkingSpinnerView`) rather than a
            // clock-driven SwiftUI redraw: the render server switches the
            // frames, so a visible working row costs no main-thread work
            // per frame (DESIGN.md §4.5 "updates while visible", §8.57),
            // and a list update that moves the row does not cancel it.
            // (The tray shows a static working image, not this cycle.)
            WorkingSpinnerView(glyphFontSize: size * Self.glyphSizeRatio, size: size, spinning: spinning)
                .frame(width: size, height: size)
        }
    }

    /// The idle ✻ at the status glyph size; the working spinner
    /// (`WorkingSpinnerView`) draws its frames at the same size, so idle
    /// and working differ only in opacity and motion. Every glyph string
    /// carries a trailing U+FE0E (VARIATION SELECTOR-15) forcing text
    /// presentation so it renders as the plain glyph instead of a colored
    /// emoji — same technique as the tray's ✻
    /// emblem (TrayIconRenderer.emblemText). Verify on-device (T2) that
    /// none of them turn into a color glyph.
    private func statusGlyph(_ glyph: String) -> some View {
        Text(glyph)
            .font(.system(size: size * Self.glyphSizeRatio))
    }

    /// window-design.html row symbol: ✻ font-size 15.5 on a 20-unit box
    /// (the brief's 15-16px-at-20px range). Starting value only; the three
    /// symbols' optical weight wants a final on-device pass, same idea as
    /// `TrayIconMetrics`. If the smaller-faced spinner frames (✳ ✶)
    /// visibly shrink mid-cycle on device, a per-frame scale table is the
    /// sanctioned fix (M22 brief) — left uniform unless that shrink is seen
    /// on device.
    private static let glyphSizeRatio: CGFloat = 15.5 / 20
    /// window-design.html waiting symbol: stroke-width 1.7 on a 20-unit box.
    private static let waitingLineWidthRatio: CGFloat = 1.7 / 20
    /// window-design.html waiting symbol: "!" font-size 10.5 on a 20-unit box.
    private static let waitingBangSizeRatio: CGFloat = 10.5 / 20

    /// The color of a status symbol (DESIGN.md §3.1, §9 "state colors"):
    /// orange for waiting; nil for working and idle, which use the label
    /// color.
    static func statusTintNSColor(for kind: RowSymbolKind) -> NSColor? {
        switch kind {
        case .waiting: return SurfaceColors.waitingNSColor
        case .working, .idle: return nil
        }
    }

    /// The unreviewed dot's fill (DESIGN.md §3.1).
    static let unreviewedDotNSColor = SurfaceColors.unreviewedNSColor

    private static let waitingColor = Color(nsColor: statusTintNSColor(for: .waiting) ?? .labelColor)

    private var unreviewedDot: some View {
        ZStack {
            Circle().fill(Color(nsColor: Self.unreviewedDotNSColor))
            Circle().strokeBorder(Color.white.opacity(0.85), lineWidth: 1)
        }
        .frame(width: size * 0.44, height: size * 0.44)
    }
}

/// Outlined speech-bubble tail-down-left path, traced from
/// window-design.html's waiting symbol SVG path (a 20-unit-box rounded rect,
/// corner radius 2.6, with the bottom-left corner replaced by a tail down
/// to (5.1, 18.4)). The mock's own tiny tail-tip rounding (r 0.62) is
/// approximated here by the stroke's round line join rather than a fifth
/// arc — close enough at row-symbol scale; a starting point per the M22
/// brief, not a pixel-exact trace.
private struct SpeechBubbleShape: Shape {
    func path(in rect: CGRect) -> Path {
        let scale = min(rect.width, rect.height) / 20
        func p(_ x: CGFloat, _ y: CGFloat) -> CGPoint {
            CGPoint(x: rect.minX + x * scale, y: rect.minY + y * scale)
        }
        let r = 2.6 * scale

        var path = Path()
        path.move(to: p(3.2, 1.6))
        path.addLine(to: p(16.8, 1.6))
        // Top-right corner.
        path.addRelativeArc(center: p(16.8, 4.2), radius: r, startAngle: .degrees(-90), delta: .degrees(90))
        path.addLine(to: p(19.4, 12.4))
        // Bottom-right corner.
        path.addRelativeArc(center: p(16.8, 12.4), radius: r, startAngle: .degrees(0), delta: .degrees(90))
        path.addLine(to: p(8.7, 15.0))
        // Tail, down to the tip and back up to the bottom-left corner.
        path.addLine(to: p(5.1, 18.4))
        path.addLine(to: p(4.05, 15.0))
        path.addLine(to: p(3.2, 15.0))
        // Bottom-left corner.
        path.addRelativeArc(center: p(3.2, 12.4), radius: r, startAngle: .degrees(90), delta: .degrees(90))
        path.addLine(to: p(0.6, 4.2))
        // Top-left corner, closing back to the start point.
        path.addRelativeArc(center: p(3.2, 4.2), radius: r, startAngle: .degrees(180), delta: .degrees(90))
        path.closeSubpath()
        return path
    }
}
