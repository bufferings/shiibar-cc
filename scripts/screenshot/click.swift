#!/usr/bin/env swift
// Moves the pointer to a screen point and clicks there with posted mouse
// events (docs/DEVELOPMENT.md, README screenshots).
//
//   swift scripts/screenshot/click.swift <x> <y> [clicks]
//
// Coordinates are in points from the top left of the main display. clicks
// defaults to 1; 2 is a double click; 0 only moves the pointer, which takes
// the hover off a row without closing an open popover (a click outside it
// would close it). Posted events do not activate the terminal that runs
// this, so the clicked app stays key and its selection keeps the accent
// color. Needs the Accessibility permission for the terminal app.
import CoreGraphics
import Foundation

let args = CommandLine.arguments
guard args.count >= 3, let x = Double(args[1]), let y = Double(args[2]) else {
    FileHandle.standardError.write("usage: click.swift <x> <y> [clicks]\n".data(using: .utf8)!)
    exit(2)
}
// A malformed or negative clicks value is an error rather than a default,
// since 0 (move only) and 1 (click) differ in effect.
guard args.count <= 4, let clicks = args.count > 3 ? Int(args[3]) : 1, clicks >= 0 else {
    FileHandle.standardError.write("usage: click.swift <x> <y> [clicks >= 0]\n".data(using: .utf8)!)
    exit(2)
}
let point = CGPoint(x: x, y: y)
let source = CGEventSource(stateID: .hidSystemState)

func post(_ type: CGEventType, clickState: Int64 = 0) {
    let event = CGEvent(mouseEventSource: source, mouseType: type, mouseCursorPosition: point, mouseButton: .left)!
    if clickState > 0 { event.setIntegerValueField(.mouseEventClickState, value: clickState) }
    event.post(tap: .cghidEventTap)
}

post(.mouseMoved)
usleep(100_000)
for state in stride(from: 1, through: clicks, by: 1) {
    post(.leftMouseDown, clickState: Int64(state))
    usleep(50_000)
    post(.leftMouseUp, clickState: Int64(state))
    usleep(80_000)
}
