#!/usr/bin/env swift
// Lists the on-screen windows with their owner, window number, layer and
// bounds in points, for finding the rectangle to crop from a full-screen
// capture (docs/DEVELOPMENT.md, README screenshots).
//
//   swift scripts/screenshot/windows.swift [owner-substring]
//
// The owner filter is case-insensitive. Menu bar status items are not
// listed (they belong to the system); get their position from System
// Events instead (`menu bar items of menu bar 2` of the app's process).
import CoreGraphics
import Foundation

let filter = CommandLine.arguments.dropFirst().first
let windows = CGWindowListCopyWindowInfo([.optionOnScreenOnly], kCGNullWindowID) as? [[String: Any]] ?? []
for window in windows {
    let owner = window[kCGWindowOwnerName as String] as? String ?? ""
    if let filter, !owner.localizedCaseInsensitiveContains(filter) { continue }
    let bounds = window[kCGWindowBounds as String] as? [String: Any] ?? [:]
    let number = window[kCGWindowNumber as String] ?? ""
    let layer = window[kCGWindowLayer as String] ?? ""
    let x = bounds["X"] ?? "", y = bounds["Y"] ?? "", w = bounds["Width"] ?? "", h = bounds["Height"] ?? ""
    print("\(owner) number=\(number) layer=\(layer) x=\(x) y=\(y) w=\(w) h=\(h)")
}
