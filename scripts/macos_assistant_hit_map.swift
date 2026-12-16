#!/usr/bin/env swift
// Print which parts of the running Rune desktop assistant window take pointer
// hits. It asks WindowServer which window is topmost on a 10 pt grid inside
// the assistant window's bounds: `#` is the assistant, `.` is any other window.
//
// Usage: start Rune, open the assistant, then `swift scripts/macos_assistant_hit_map.swift`.
// Optional argument: owner name (default "Rune"). Only owner and bounds are
// read, so no Screen Recording permission is needed. Run it with the assistant
// bubble closed and open to compare.

import AppKit
import CoreGraphics

let owner = CommandLine.arguments.count > 1 ? CommandLine.arguments[1] : "Rune"
let step: CGFloat = 10

guard
  let infos = CGWindowListCopyWindowInfo([.optionOnScreenOnly], kCGNullWindowID)
    as? [[String: Any]]
else {
  print("Could not list windows.")
  exit(1)
}

// The assistant panel: floating layer (3), 340x360.
let match = infos.first { info in
  guard (info[kCGWindowOwnerName as String] as? String) == owner,
    (info[kCGWindowLayer as String] as? Int) == 3,
    let boundsDict = info[kCGWindowBounds as String] as? NSDictionary,
    let bounds = CGRect(dictionaryRepresentation: boundsDict)
  else { return false }
  return bounds.width == 340 && bounds.height == 360
}

guard let window = match,
  let number = window[kCGWindowNumber as String] as? Int,
  let boundsDict = window[kCGWindowBounds as String] as? NSDictionary,
  let bounds = CGRect(dictionaryRepresentation: boundsDict)
else {
  print("No 340x360 layer-3 window owned by \(owner). Is the assistant open?")
  exit(1)
}

// CGWindow bounds are top-left global points; windowNumber(at:) wants AppKit
// bottom-left points around the primary screen's height.
let primaryHeight = NSScreen.screens.first?.frame.height ?? 0
print("window \(number) at \(bounds) ('#' = assistant takes the click, '.' = passes through)")

var y = bounds.minY + step / 2
while y < bounds.maxY {
  var line = ""
  var x = bounds.minX + step / 2
  while x < bounds.maxX {
    let hit = NSWindow.windowNumber(
      at: CGPoint(x: x, y: primaryHeight - y), belowWindowWithWindowNumber: 0)
    line += hit == number ? "#" : "."
    x += step
  }
  print(line)
  y += step
}
