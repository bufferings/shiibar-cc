// The split between the list and the conversation pane, and the controls
// that set it (DESIGN.md §4.5 "pane layout" / "bottom pane" / "column
// boundary drag", §8.53, §8.78, §9; docs/window-design.html "right layout",
// "bottom layout"): the divider band with its grip, the window header
// row's two layout icons, and the bottom pane's title row with its step
// control. The step and height arithmetic lives in ShiibarCcCore
// (`PaneSize`, `BottomPane`, `ListColumnWidth`); the model owns what is
// remembered.

import AppKit
import ShiibarCcCore
import SwiftUI

// MARK: - Split

/// The list and the pane with the divider band between them. The list and
/// the pane are placed by one `Layout` in both layouts, so a layout switch
/// keeps their view identities (the list's scroll position, the pane's web
/// view host). Only this view observes the list column width, so a band
/// drag re-lays out the split without re-evaluating the rest of the
/// surface.
struct PaneSplitView<ListPart: View, PanePart: View>: View {
    @ObservedObject var model: MainSurfaceModel
    @ObservedObject var columnWidth: ListColumnWidthStore
    let layout: PaneLayout
    let textSize: TextSize
    let width: CGFloat
    @ViewBuilder let list: ListPart
    @ViewBuilder let pane: PanePart
    /// The pane block's height while the bottom band is dragged (nil = the
    /// step's height).
    @State private var dragHeight: CGFloat?
    /// The height the pointer asks for during the drag (not floored at the
    /// title row); the release reads it.
    @State private var dragPointerHeight: CGFloat?
    @State private var dragStartHeight: CGFloat = 0
    @Environment(\.surfaceScale) private var scale
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    private var band: CGFloat { CGFloat(BottomPane.bandThickness) }

    /// The band and the title row: the least the normal step shows.
    private var minimumPaneHeight: CGFloat { band + scale.bottomPaneTitleRowHeight }

    var body: some View {
        GeometryReader { geometry in
            let area = geometry.size.height
            let listWidth = layout == .right
                ? CGFloat(columnWidth.shownWidth(windowWidth: Double(width), textSize: textSize))
                : width
            SplitLayout(
                layout: layout,
                listWidth: listWidth,
                paneBlockHeight: layout == .bottom ? (dragHeight ?? stepHeight(area: area)) : 0,
                band: band
            ) {
                list.clipped()
                    .transaction(Self.keepSplitAnimationOut)
                DividerBandView(layout: layout)
                    .overlay(dragArea(area: area))
                    .transaction(Self.keepSplitAnimationOut)
                pane.clipped()
                    .transaction(Self.keepSplitAnimationOut)
            }
            // Only the split's geometry moves gradually, and only for the
            // changes `BottomPane.stepAnimationDuration(for:reduceMotion:)`
            // names: `SplitLayout` interpolates `paneBlockHeight`.
            .transaction { [layout, reduceMotion] transaction in
                guard layout == .bottom else { return }
                if let duration = BottomPane.stepAnimationDuration(
                    for: transaction.paneChangeCause, reduceMotion: reduceMotion) {
                    transaction.animation = .easeOut(duration: duration)
                }
            }
        }
    }

    /// The list, the band and the pane take a pane change's frames from
    /// `SplitLayout` frame by frame; their own content does not animate
    /// (no cross-fades in the list or the pane's web view host).
    private static func keepSplitAnimationOut(_ transaction: inout Transaction) {
        if transaction.paneChangeCause != nil {
            transaction.animation = nil
        }
    }

    /// The pane block's height at the current step (§4.5 "bottom pane").
    private func stepHeight(area: CGFloat) -> CGFloat {
        CGFloat(BottomPane.height(
            size: model.list.paneSize, fraction: model.bottomPaneFraction,
            area: Double(area), minimumHeight: Double(minimumPaneHeight)))
    }

    @ViewBuilder
    private func dragArea(area: CGFloat) -> some View {
        switch layout {
        case .right:
            // §4.5 "column boundary drag": the band moves the list column's
            // edge; a double click returns it to the default width.
            DividerBandDragArea(
                layout: .right,
                onBegin: { columnWidth.beginDrag(windowWidth: Double(width), textSize: textSize) },
                onDrag: { delta in columnWidth.updateDrag(delta: delta, windowWidth: Double(width)) },
                onEnd: { _ in columnWidth.endDrag() },
                onCancel: { columnWidth.cancelDrag() },
                onDoubleClick: { columnWidth.resetToDefault() }
            )
        case .bottom:
            // §4.5 "bottom pane": the pane follows the band and stays where
            // it is released (near either end it minimizes or maximizes); a
            // click on the minimized band opens it; a double click goes back
            // to the default height.
            DividerBandDragArea(
                layout: .bottom,
                onBegin: {
                    dragStartHeight = stepHeight(area: area)
                    model.paneBandPressChanged(true)
                },
                onDrag: { delta in
                    var transaction = Transaction()
                    transaction.disablesAnimations = true
                    transaction.paneChangeCause = .bandDrag
                    let pointerHeight = min(max(dragStartHeight + CGFloat(delta), band), area)
                    withTransaction(transaction) {
                        dragPointerHeight = pointerHeight
                        dragHeight = CGFloat(BottomPane.dragDisplayHeight(
                            pointerHeight: Double(pointerHeight), area: Double(area),
                            minimumHeight: Double(minimumPaneHeight)))
                    }
                },
                onEnd: { moved in
                    // The step's height takes over from the drag height in
                    // the same change, so a release near an end moves from
                    // where it was released, and one in the middle stays.
                    withPaneChange(moved ? .bandRelease : .bandClick) {
                        if moved, let height = dragPointerHeight {
                            model.paneBandReleased(
                                height: Double(height), area: Double(area), minimumHeight: Double(minimumPaneHeight))
                        } else if !moved {
                            model.paneBandClicked()
                        }
                        dragHeight = nil
                        dragPointerHeight = nil
                        model.paneBandPressChanged(false)
                    }
                },
                onCancel: {
                    dragHeight = nil
                    dragPointerHeight = nil
                    model.paneBandPressChanged(false)
                },
                onDoubleClick: { model.paneBandDoubleClicked() }
            )
        }
    }
}

/// The operation behind the current change of the split
/// (`BottomPane.stepAnimationDuration(for:reduceMotion:)`); nil for every
/// other change.
private struct PaneChangeCauseKey: TransactionKey {
    static let defaultValue: PaneChangeCause? = nil
}

extension Transaction {
    var paneChangeCause: PaneChangeCause? {
        get { self[PaneChangeCauseKey.self] }
        set { self[PaneChangeCauseKey.self] = newValue }
    }
}

/// Runs `body` with its state changes marked as made by `cause`, so the
/// split decides whether to move gradually (`PaneSplitView`).
@MainActor
func withPaneChange(_ cause: PaneChangeCause, _ body: () -> Void) {
    withTransaction(\.paneChangeCause, cause, body)
}

/// Places the split's three subviews — the list, the band, the pane — side
/// by side (the right layout) or one above the other (the bottom layout).
/// `paneBlockHeight` is the band and the pane together, in the bottom
/// layout only; it is the animatable value, so a pane change in an animated
/// transaction re-places the subviews frame by frame.
private struct SplitLayout: Layout {
    let layout: PaneLayout
    let listWidth: CGFloat
    var paneBlockHeight: CGFloat
    let band: CGFloat

    var animatableData: CGFloat {
        get { paneBlockHeight }
        set { paneBlockHeight = newValue }
    }

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        proposal.replacingUnspecifiedDimensions()
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        guard subviews.count == 3 else { return }
        let frames: [CGRect]
        switch layout {
        case .right:
            let list = min(listWidth, max(0, bounds.width - band))
            frames = [
                CGRect(x: bounds.minX, y: bounds.minY, width: list, height: bounds.height),
                CGRect(x: bounds.minX + list, y: bounds.minY, width: band, height: bounds.height),
                CGRect(x: bounds.minX + list + band, y: bounds.minY,
                       width: max(0, bounds.width - list - band), height: bounds.height),
            ]
        case .bottom:
            let block = min(max(paneBlockHeight, band), bounds.height)
            let listHeight = bounds.height - block
            frames = [
                CGRect(x: bounds.minX, y: bounds.minY, width: bounds.width, height: listHeight),
                CGRect(x: bounds.minX, y: bounds.minY + listHeight, width: bounds.width, height: band),
                CGRect(x: bounds.minX, y: bounds.minY + listHeight + band,
                       width: bounds.width, height: max(0, block - band)),
            ]
        }
        for (subview, frame) in zip(subviews, frames) {
            subview.place(at: frame.origin, anchor: .topLeading, proposal: ProposedViewSize(frame.size))
        }
    }
}

// MARK: - Divider band

/// The divider band (window-design.html `.divider` / `.vdivider`): the
/// heading band's ground with a 1pt line along each long edge and a grip at
/// its center (§9 sizes). Horizontal in the bottom layout, vertical in the
/// right layout.
struct DividerBandView: View {
    let layout: PaneLayout
    @State private var hovering = false

    var body: some View {
        let grip = RoundedRectangle(cornerRadius: 2)
            .fill(Color.gray.opacity(hovering ? 0.7 : 0.45))
        ZStack {
            SurfaceColors.sectionBand
            if layout == .bottom {
                VStack(spacing: 0) {
                    Rectangle().fill(SurfaceColors.line).frame(height: 1)
                    Spacer(minLength: 0)
                    Rectangle().fill(SurfaceColors.line).frame(height: 1)
                }
                grip.frame(width: CGFloat(BottomPane.gripLength), height: CGFloat(BottomPane.gripThickness))
            } else {
                HStack(spacing: 0) {
                    Rectangle().fill(SurfaceColors.line).frame(width: 1)
                    Spacer(minLength: 0)
                    Rectangle().fill(SurfaceColors.line).frame(width: 1)
                }
                grip.frame(width: CGFloat(BottomPane.gripThickness), height: CGFloat(BottomPane.gripLength))
            }
        }
        .onHover { hovering = $0 }
    }
}

/// Hosts the AppKit view that tracks a band drag (cursor, screen-coordinate
/// travel, click, double click). The callbacks are refreshed on every
/// update, so they read the current sizes.
struct DividerBandDragArea: NSViewRepresentable {
    let layout: PaneLayout
    let onBegin: () -> Void
    let onDrag: (Double) -> Void
    /// Whether the pointer moved past `BottomPane.dragStartDistance`
    /// (false = a click).
    let onEnd: (Bool) -> Void
    let onCancel: () -> Void
    let onDoubleClick: () -> Void

    func makeNSView(context: Context) -> DividerBandDragView {
        let view = DividerBandDragView()
        apply(to: view)
        return view
    }

    func updateNSView(_ nsView: DividerBandDragView, context: Context) {
        apply(to: nsView)
    }

    private func apply(to view: DividerBandDragView) {
        view.axis = layout == .right ? .horizontal : .vertical
        view.onBegin = onBegin
        view.onDrag = onDrag
        view.onEnd = onEnd
        view.onCancel = onCancel
        view.onDoubleClick = onDoubleClick
    }
}

/// The band's drag area (§4.5 "column boundary drag" / "bottom pane", §9):
/// nothing drawn, a resize cursor along the band's axis of travel. A single
/// press starts a drag whose travel is read in screen coordinates (the view
/// itself moves with the band, so its own coordinates would drift):
/// rightward for the vertical band, upward for the horizontal band — both
/// make the side it grows positive (the list column, the bottom pane). A
/// double click is reported instead of a drag. It never lets a press move
/// the window.
final class DividerBandDragView: NSView {
    enum Axis {
        /// The vertical band: travel left and right.
        case horizontal
        /// The horizontal band: travel up and down.
        case vertical
    }

    var axis: Axis = .horizontal {
        didSet { if axis != oldValue { window?.invalidateCursorRects(for: self) } }
    }
    var onBegin: () -> Void = {}
    var onDrag: (Double) -> Void = { _ in }
    var onEnd: (Bool) -> Void = { _ in }
    var onCancel: () -> Void = {}
    var onDoubleClick: () -> Void = {}
    /// The screen location of the pointer; injected for tests.
    var pointerLocation: () -> NSPoint = { NSEvent.mouseLocation }
    private var start: NSPoint = .zero
    private(set) var isDragging = false
    /// The pointer moved past `BottomPane.dragStartDistance` in this drag.
    private(set) var hasMoved = false

    /// A transparent view moves the window by default in a window with a
    /// hidden title bar; the band press must start the resize instead.
    override var mouseDownCanMoveWindow: Bool { false }

    override func acceptsFirstMouse(for event: NSEvent?) -> Bool { true }

    private var cursor: NSCursor { axis == .horizontal ? .resizeLeftRight : .resizeUpDown }

    override func resetCursorRects() {
        addCursorRect(bounds, cursor: cursor)
    }

    override func mouseDown(with event: NSEvent) {
        if event.clickCount >= 2 {
            isDragging = false
            onDoubleClick()
            return
        }
        isDragging = true
        hasMoved = false
        start = pointerLocation()
        onBegin()
    }

    override func mouseDragged(with event: NSEvent) {
        guard isDragging else { return }
        // The pointer can leave the band while the size is held at an end of
        // its range; the cursor stays the resize one until mouse-up.
        cursor.set()
        let location = pointerLocation()
        let delta = axis == .horizontal ? location.x - start.x : location.y - start.y
        if abs(delta) >= CGFloat(BottomPane.dragStartDistance) { hasMoved = true }
        guard hasMoved else { return }
        onDrag(Double(delta))
    }

    override func mouseUp(with event: NSEvent) {
        guard isDragging else { return }
        isDragging = false
        onEnd(hasMoved)
    }

    /// Leaving the window while the mouse is held (the window closes) means
    /// no mouse-up arrives here: the drag ends without changing anything.
    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        guard window == nil, isDragging else { return }
        isDragging = false
        onCancel()
    }
}

// MARK: - Icon segmented control

/// One bordered control of icon segments side by side (window-design.html
/// `.lay`): a 1pt line between the segments, the card ground, and the
/// chosen segment on the ON ground of the app's toggles (the accent color
/// while the surface is key, gray while not — §4.5 "list surface colors").
/// The window header row's layout control and the bottom pane's step
/// control are both this control, with the same sizes (§4.5 "text size").
struct IconSegmentedControl<Item: Hashable, Icon: View>: View {
    let items: [Item]
    let selected: Item
    let isKey: Bool
    /// Each segment's tooltip and accessibility name.
    let tooltip: (Item) -> String
    let onSelect: (Item) -> Void
    @ViewBuilder let icon: (Item) -> Icon
    @Environment(\.surfaceScale) private var scale

    var body: some View {
        HStack(spacing: 0) {
            ForEach(Array(items.enumerated()), id: \.element) { index, item in
                if index > 0 {
                    Rectangle().fill(SurfaceColors.line)
                        .frame(width: SurfaceMetrics.layoutSegmentLine, height: scale.layoutSegmentHeight)
                }
                segment(item)
            }
        }
        .background(SurfaceColors.card)
        .clipShape(RoundedRectangle(cornerRadius: 7))
        .overlay(RoundedRectangle(cornerRadius: 7).strokeBorder(SurfaceColors.line, lineWidth: 1))
    }

    private func segment(_ item: Item) -> some View {
        let on = item == selected
        return Button { onSelect(item) } label: {
            icon(item)
                .frame(width: scale.layoutSegmentWidth, height: scale.layoutSegmentHeight)
                .foregroundStyle(on ? SurfaceColors.controlOnForeground(isKey: isKey) : SurfaceColors.toggleOff)
                .background(on ? SurfaceColors.controlOnGround(isKey: isKey) : Color.clear)
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .help(tooltip(item))
        .accessibilityLabel(tooltip(item))
        .accessibilityAddTraits(on ? .isSelected : [])
    }
}

/// The 16-unit icon box of the segmented controls' icons, centered in the
/// drawing rectangle.
private struct IconGrid {
    let s: CGFloat
    let ox: CGFloat
    let oy: CGFloat

    init(_ rect: CGRect) {
        s = min(rect.width, rect.height) / 16
        ox = rect.minX + (rect.width - 16 * s) / 2
        oy = rect.minY + (rect.height - 16 * s) / 2
    }

    func rect(_ x: CGFloat, _ y: CGFloat, _ w: CGFloat, _ h: CGFloat) -> CGRect {
        CGRect(x: ox + x * s, y: oy + y * s, width: w * s, height: h * s)
    }

    func point(_ x: CGFloat, _ y: CGFloat) -> CGPoint {
        CGPoint(x: ox + x * s, y: oy + y * s)
    }

    /// The window frame every icon draws.
    func addFrame(to path: inout Path) {
        path.addRoundedRect(in: rect(2, 2.5, 12, 11), cornerSize: CGSize(width: 2 * s, height: 2 * s))
    }
}

/// An icon of a segmented control: the outline stroked and the filled part
/// filled, in the segment's foreground.
private struct SegmentIconView<S: Shape>: View {
    let outline: S
    let fill: S
    let size: CGFloat
    let lineWidth: CGFloat

    var body: some View {
        ZStack {
            outline.stroke(style: StrokeStyle(lineWidth: lineWidth, lineCap: .round, lineJoin: .round))
            fill.fill()
        }
        .frame(width: size, height: size)
    }
}

// MARK: - Layout control (the window header row)

/// The window header row's layout control (window-design.html `.lay`): two
/// icons in one bordered segment — the conversation pane on the right, at
/// the bottom.
struct PaneLayoutControl: View {
    let selected: PaneLayout
    let isKey: Bool
    let onSelect: (PaneLayout) -> Void
    @Environment(\.surfaceScale) private var scale

    static let order: [PaneLayout] = [.right, .bottom]

    /// Each icon's tooltip and accessibility name.
    static func tooltip(_ layout: PaneLayout) -> String {
        layout == .right ? "Conversation on the right" : "Conversation at the bottom"
    }

    var body: some View {
        IconSegmentedControl(
            items: Self.order, selected: selected, isKey: isKey,
            tooltip: Self.tooltip, onSelect: onSelect
        ) { layout in
            PaneLayoutIconView(layout: layout, size: scale.layoutIcon, lineWidth: scale.layoutIconLine)
        }
    }
}

/// A window with the conversation pane drawn on the right or at the
/// bottom, the pane filled (window-design.html `i-pane-right` /
/// `i-pane-bottom`, 16-unit box).
struct PaneLayoutIconView: View {
    let layout: PaneLayout
    var size: CGFloat = 13
    var lineWidth: CGFloat = 1.5

    var body: some View {
        SegmentIconView(
            outline: PaneLayoutIconShape(layout: layout, part: .outline),
            fill: PaneLayoutIconShape(layout: layout, part: .pane),
            size: size, lineWidth: lineWidth)
    }
}

struct PaneLayoutIconShape: Shape {
    enum Part { case outline, pane }

    let layout: PaneLayout
    let part: Part

    func path(in rect: CGRect) -> Path {
        let grid = IconGrid(rect)
        var path = Path()
        switch part {
        case .outline:
            grid.addFrame(to: &path)
            if layout == .right {
                path.move(to: grid.point(9, 2.5))
                path.addLine(to: grid.point(9, 13.5))
            } else {
                path.move(to: grid.point(2, 8.6))
                path.addLine(to: grid.point(14, 8.6))
            }
        case .pane:
            let corner = 1.4 * grid.s
            let box = layout == .right ? grid.rect(9, 3.1, 4.4, 9.8) : grid.rect(2.6, 8.6, 10.8, 4.3)
            path.addPath(Path(roundedRect: box, cornerRadii: layout == .right
                ? RectangleCornerRadii(topLeading: 0, bottomLeading: 0, bottomTrailing: corner, topTrailing: corner)
                : RectangleCornerRadii(topLeading: 0, bottomLeading: corner, bottomTrailing: corner, topTrailing: 0)))
        }
        return path
    }
}

// MARK: - Bottom pane title row

/// The bottom pane's title row (window-design.html `.dbar`): the
/// conversation's label line and title (or the no-selection line) on the
/// pane's ground, the step control at the right end, a 1pt line under it. A double
/// click on the row maximizes the pane or brings it back (§4.5 "bottom
/// pane").
struct BottomPaneTitleRow: View {
    enum Title: Equatable {
        case conversation(labelAndElapsed: String, title: String)
        case noSelection
    }

    @ObservedObject var model: MainSurfaceModel
    let title: Title
    @Environment(\.surfaceScale) private var scale

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: SurfaceMetrics.headerSpacing) {
                titleText
                    .frame(maxWidth: .infinity, alignment: .leading)
                PaneStepControl(selected: model.list.paneSize, isKey: model.list.isSurfaceKey) { size in
                    model.paneStepClicked(size)
                }
            }
            .frame(height: scale.bottomPaneTitleContentHeight)
            .padding(.leading, 14)
            .padding(.trailing, 8)
            .padding(.top, scale.bottomPaneTitleTop)
            .padding(.bottom, scale.bottomPaneTitleBottom)
            .background(DoubleClickArea { model.paneTitleDoubleClicked() })
            Rectangle().fill(SurfaceColors.line).frame(height: 1)
        }
        .background(SurfaceColors.paneBackground)
    }

    @ViewBuilder
    private var titleText: some View {
        switch title {
        case .conversation(let labelAndElapsed, let title):
            VStack(alignment: .leading, spacing: scale.paneTitleSpacing) {
                Text(labelAndElapsed)
                    .font(.system(size: scale.paneLabelFont))
                    .foregroundStyle(SurfaceColors.secondary)
                    .lineLimit(1)
                    .truncationMode(.middle)
                Text(title)
                    .font(.system(size: scale.paneTitleBottomFont, weight: .semibold))
                    .lineLimit(1)
                    .truncationMode(.tail)
            }
        case .noSelection:
            Text(ConversationPaneContent.noSelectionText)
                .font(.system(size: scale.centeredLineFont))
                .foregroundStyle(SurfaceColors.secondary)
                .lineLimit(1)
        }
    }
}

/// The step control (§4.5 "bottom pane"; window-design.html `.steps`):
/// Minimize, Normal and Maximize in one bordered control, the current step
/// selected. A segment sets its step directly.
struct PaneStepControl: View {
    let selected: PaneSize
    let isKey: Bool
    let onSelect: (PaneSize) -> Void
    @Environment(\.surfaceScale) private var scale

    static let order: [PaneSize] = [.minimized, .normal, .maximized]

    /// Each segment's tooltip and accessibility name.
    static func tooltip(_ size: PaneSize) -> String {
        switch size {
        case .minimized: return "Minimize"
        case .normal: return "Normal"
        case .maximized: return "Maximize"
        }
    }

    var body: some View {
        IconSegmentedControl(
            items: Self.order, selected: selected, isKey: isKey,
            tooltip: Self.tooltip, onSelect: onSelect
        ) { size in
            PaneStepIconView(size: size, iconSize: scale.layoutIcon, lineWidth: scale.layoutIconLine)
        }
    }
}

/// A window with its bottom part filled as far as the step reaches
/// (window-design.html `i-step-min` / `i-step-half` / `i-step-max`,
/// 16-unit box): a thin strip, the bottom half under a line across the
/// middle, or all but a strip under the top edge.
struct PaneStepIconView: View {
    let size: PaneSize
    var iconSize: CGFloat = 13
    var lineWidth: CGFloat = 1.5

    var body: some View {
        SegmentIconView(
            outline: PaneStepIconShape(size: size, part: .outline),
            fill: PaneStepIconShape(size: size, part: .fill),
            size: iconSize, lineWidth: lineWidth)
    }
}

struct PaneStepIconShape: Shape {
    enum Part { case outline, fill }

    let size: PaneSize
    let part: Part

    /// Where the filled part starts, in the 16-unit box (it ends at the
    /// frame's bottom edge, 13.5, inside the line).
    static func fillTop(_ size: PaneSize) -> CGFloat {
        switch size {
        case .minimized: return 11.4
        case .normal: return 8.4
        case .maximized: return 4.6
        }
    }

    func path(in rect: CGRect) -> Path {
        let grid = IconGrid(rect)
        var path = Path()
        switch part {
        case .outline:
            grid.addFrame(to: &path)
            if size == .normal {
                path.move(to: grid.point(2, 8.4))
                path.addLine(to: grid.point(14, 8.4))
            }
        case .fill:
            let top = Self.fillTop(size)
            let corner = 1.4 * grid.s
            path.addPath(Path(
                roundedRect: grid.rect(2.6, top, 10.8, 13.5 - top),
                cornerRadii: RectangleCornerRadii(
                    topLeading: 0, bottomLeading: corner, bottomTrailing: corner, topTrailing: 0)))
        }
        return path
    }
}

/// Reports a double click on the empty parts of a row (the controls on it
/// take their own clicks). It never moves the window.
struct DoubleClickArea: NSViewRepresentable {
    let onDoubleClick: () -> Void

    func makeNSView(context: Context) -> DoubleClickView {
        let view = DoubleClickView()
        view.onDoubleClick = onDoubleClick
        return view
    }

    func updateNSView(_ nsView: DoubleClickView, context: Context) {
        nsView.onDoubleClick = onDoubleClick
    }

    final class DoubleClickView: NSView {
        var onDoubleClick: () -> Void = {}

        override var mouseDownCanMoveWindow: Bool { false }

        override func mouseDown(with event: NSEvent) {
            if event.clickCount == 2 { onDoubleClick() }
        }
    }
}
