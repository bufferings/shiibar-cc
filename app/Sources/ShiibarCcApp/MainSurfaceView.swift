// The single layout shown by both the popover and the window (DESIGN.md
// §4.5 "pane layout" / "bottom pane", §8.49, §8.78; docs/window-design.html).
// The header row on top; under it the list and the conversation pane, split
// by a divider band. The right layout: the list column on the left — at the
// width remembered from a band drag, else at a width that follows the text
// size — and the pane on the right. The bottom layout: the list on top, the
// pane below it at its step (minimized / normal / maximized), and the bottom
// panel at the surface's bottom. The popover is always the bottom layout;
// the window shows the layout picked with the header row's icons. Both
// roots hand the text size's ratio to every view below through
// `\.surfaceScale` (DESIGN.md §4.5 "text size").

import AppKit
import ShiibarCcCore
import SwiftUI

struct MainSurfaceView: View {
    @ObservedObject var model: MainSurfaceModel
    @ObservedObject var textSize: TextSizeStore
    let surface: MainSurface

    var body: some View {
        GeometryReader { geometry in
            // In full screen a title bar the system keeps on screen would
            // cover the header row: the content starts below it (0 in every
            // other case).
            let topInset = CGFloat(model.topInset(for: surface))
            content(width: geometry.size.width)
                .frame(width: geometry.size.width, height: max(0, geometry.size.height - topInset))
                .padding(.top, topInset)
        }
        .ignoresSafeArea()
        .environment(\.surfaceScale, scale)
    }

    private var layout: PaneLayout { model.layout(of: surface) }

    private var listBackground: Color { SurfaceColors.listBackground }

    private var paneBackground: Color { SurfaceColors.paneBackground }

    /// This view sets the environment value, so it computes its own copy.
    private var scale: SurfaceScale { SurfaceScale(ratio: CGFloat(textSize.size.ratio)) }

    /// One tree for both layouts, so the header row and the list keep their
    /// view identities when the layout changes (§4.5 "pane layout": the
    /// key target stays). A header row built anew would bring a new search
    /// field, and a new field honors the surface's latest focus request on
    /// its first update (`ConversationsSearchField`), which would move the
    /// focus to it; a list built anew would lose the list's scroll
    /// position.
    private func content(width: CGFloat) -> some View {
        VStack(spacing: 0) {
            // Across the surface, above the list and the pane (§4.5 "header
            // row"). The right layout draws a line under it; in the bottom
            // layout the list's first band draws its own top line.
            HeaderRowView(model: model, surface: surface, width: width, textSize: textSize.size)
                .frame(width: width)
                .background(listBackground)
            if layout == .right {
                Rectangle().fill(SurfaceColors.line).frame(height: 1)
            }
            if layout == .bottom, let line = model.searchResultsLine {
                // §4.6 "search field": above the list and the bottom pane,
                // so it shows in every step of the pane (a maximized pane's
                // band sits under it).
                SearchResultsLineView(line: line)
                    .frame(width: width)
                    .background(listBackground)
            }
            PaneSplitView(
                model: model,
                columnWidth: model.listColumnWidth,
                layout: layout,
                textSize: textSize.size,
                width: width,
                list: {
                    ListPageView(model: model, surface: surface)
                        .background(listBackground)
                },
                pane: {
                    paneArea
                        .frame(maxWidth: .infinity, maxHeight: .infinity)
                        .background(paneBackground)
                }
            )
            if layout == .bottom, let panel = model.list.listBottomPanel {
                // §4.6 "bottom panel": the warning rows, the message line and
                // the panel stay at the bottom in every step of the pane.
                VStack(spacing: 0) {
                    PanelStatusLinesView(model: model)
                    BottomPanelView(model: model, panel: panel)
                }
                .background(listBackground)
            }
        }
        .clipped()
    }

    @ViewBuilder
    private var paneArea: some View {
        switch model.list.paneContent {
        case .conversation(let pane):
            ConversationPaneView(model: model, pane: pane, surface: surface, layout: layout)
        case .noSelection:
            if layout == .bottom {
                // §4.5: the title row says so, with its step control.
                GeometryReader { proxy in
                    VStack(spacing: 0) {
                        BottomPaneTitleRow(model: model, title: .noSelection)
                        // §4.5 "bottom pane": only while the pane has room.
                        if scale.bottomPaneFitsMatchRow(paneHeight: proxy.size.height) {
                            PaneMatchRowView(model: model, layout: layout)
                        }
                        Spacer(minLength: 0)
                    }
                    .frame(width: proxy.size.width, height: proxy.size.height)
                }
            } else {
                // §4.5: the right layout without a selection — only the
                // centered line, under the empty match row while a search
                // is active (§4.6 "hit navigation").
                VStack(spacing: 0) {
                    PaneMatchRowView(model: model, layout: layout)
                    Text(ConversationPaneContent.noSelectionText)
                        .font(.system(size: scale.centeredLineFont))
                        .foregroundStyle(SurfaceColors.secondary)
                        .frame(maxWidth: .infinity, maxHeight: .infinity)
                }
            }
        case .hidden:
            // The bottom pane is minimized: only the band shows.
            Color.clear
        }
    }
}
