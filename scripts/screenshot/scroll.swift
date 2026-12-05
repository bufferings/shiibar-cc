#!/usr/bin/env swift
// Moves the pointer to a screen point and posts scroll wheel events there
// (docs/DEVELOPMENT.md, README screenshots).
//
//   swift scripts/screenshot/scroll.swift <x> <y> <delta> <count>
//
// x and y are in points. delta is the amount of each scroll wheel event,
// posted in the pixel scroll unit (not image pixels); a negative delta
// scrolls towards the end of the content. count must not be negative.
// Needs the Accessibility permission for the terminal app.
import CoreGraphics
import Foundation

let args = CommandLine.arguments
guard args.count == 5, let x = Double(args[1]), let y = Double(args[2]),
      let delta = Int32(args[3]), let count = Int(args[4]), count >= 0 else {
    FileHandle.standardError.write("usage: scroll.swift <x> <y> <delta> <count>\n".data(using: .utf8)!)
    exit(2)
}
CGEvent(mouseEventSource: nil, mouseType: .mouseMoved, mouseCursorPosition: CGPoint(x: x, y: y), mouseButton: .left)!
    .post(tap: .cghidEventTap)
usleep(100_000)
for _ in 0..<count {
    CGEvent(scrollWheelEvent2Source: nil, units: .pixel, wheelCount: 1, wheel1: delta, wheel2: 0, wheel3: 0)!
        .post(tap: .cghidEventTap)
    usleep(20_000)
}
