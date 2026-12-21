import CoreGraphics
import Foundation

/// Pure geometry for the assistant panel, kept free of AppKit so the unit
/// tests can run it without a window server.
///
/// The Dart side speaks top-left logical points in one global space; AppKit
/// speaks bottom-left points around the primary screen's height. Every
/// conversion goes through here.
enum AssistantGeometry {
  /// How far every click-through mask rect grows, in points. It keeps
  /// anti-aliased edges and the sheep's 250 ms input-frame lag from being cut.
  static let maskOutset: CGFloat = 12.0

  /// An AppKit rect (bottom-left origin) as a channel rect (top-left origin).
  static func topLeft(_ rect: CGRect, primaryHeight: CGFloat) -> CGRect {
    CGRect(
      x: rect.minX, y: primaryHeight - rect.maxY,
      width: rect.width, height: rect.height)
  }

  /// A channel rect (top-left origin) as an AppKit rect (bottom-left origin).
  static func appKit(_ rect: CGRect, primaryHeight: CGFloat) -> CGRect {
    CGRect(
      x: rect.minX, y: primaryHeight - rect.minY - rect.height,
      width: rect.width, height: rect.height)
  }

  /// The `display_info` payload: ten doubles per screen, top-left logical
  /// points (never multiplied by the scale); the scale is only column 9.
  /// `frames` and `visibleFrames` are AppKit rects; the height of the primary
  /// screen's frame is the flip origin.
  static func displayInfo(
    frames: [CGRect], visibleFrames: [CGRect], scales: [CGFloat], primaryIndex: Int
  ) -> [Double] {
    guard frames.indices.contains(primaryIndex) else { return [] }
    let height = frames[primaryIndex].height
    var flat: [Double] = []
    for index in frames.indices {
      let frame = topLeft(frames[index], primaryHeight: height)
      let work = topLeft(visibleFrames[index], primaryHeight: height)
      flat.append(contentsOf: [
        Double(frame.minX), Double(frame.minY), Double(frame.width), Double(frame.height),
        Double(work.minX), Double(work.minY), Double(work.width), Double(work.height),
        Double(scales[index]),
        index == primaryIndex ? 1.0 : 0.0,
      ])
    }
    return flat
  }

  /// The index of the frame containing `point`, else the nearest one; nil when
  /// there are no frames.
  static func screenIndex(for point: CGPoint, frames: [CGRect]) -> Int? {
    if let inside = frames.firstIndex(where: { $0.contains(point) }) { return inside }
    var best: (index: Int, distance: CGFloat)?
    for (index, frame) in frames.enumerated() {
      let dx = max(frame.minX - point.x, 0, point.x - frame.maxX)
      let dy = max(frame.minY - point.y, 0, point.y - frame.maxY)
      let distance = dx * dx + dy * dy
      if best == nil || distance < best!.distance { best = (index, distance) }
    }
    return best?.index
  }

  /// Shift a window of `size` at `proposed` (an AppKit origin) so it lies in
  /// `area`. An axis larger than the area keeps the area's left or top edge,
  /// the same rule as Dart's `clampRectToArea`.
  static func clampedOrigin(_ proposed: CGPoint, size: CGSize, in area: CGRect) -> CGPoint {
    let x: CGFloat
    if size.width >= area.width {
      x = area.minX
    } else {
      x = min(max(proposed.x, area.minX), area.maxX - size.width)
    }
    let y: CGFloat
    if size.height >= area.height {
      y = area.maxY - size.height
    } else {
      y = min(max(proposed.y, area.minY), area.maxY - size.height)
    }
    return CGPoint(x: x, y: y)
  }

  /// The click-through mask: the union of `rects` (surface-local, top-left
  /// origin) in AppKit layer coordinates, each grown by `outset` and cut to
  /// `bounds`. Empty or fully-outside rects add nothing, so an empty list
  /// gives an empty path and the whole window clicks through.
  static func maskPath(
    fromTopLeftRects rects: [CGRect], inBounds bounds: CGRect, outset: CGFloat = maskOutset
  ) -> CGPath {
    let path = CGMutablePath()
    for rect in rects where rect.width > 0 && rect.height > 0 {
      let flipped = CGRect(
        x: rect.minX, y: bounds.height - rect.maxY, width: rect.width, height: rect.height)
      let clipped = flipped.insetBy(dx: -outset, dy: -outset).intersection(bounds)
      if clipped.isNull || clipped.isEmpty { continue }
      path.addRect(clipped)
    }
    return path
  }
}

/// One runner-driven drag: anchored at the press, moved by the pointer's
/// screen displacement, ended exactly once.
struct AssistantDragSession {
  private(set) var anchorMouse: CGPoint?
  private(set) var anchorOrigin: CGPoint?
  private(set) var buttonDown = false
  private(set) var active = false

  /// Record the anchor at a primary-button press. True when a stale drag was
  /// still running (its release never arrived): the session closed it, and the
  /// caller must send that drag's one `drag_ended` before going on.
  @discardableResult
  mutating func mouseDown(mouse: CGPoint, origin: CGPoint) -> Bool {
    let wasStale = active
    active = false
    anchorMouse = mouse
    anchorOrigin = origin
    buttonDown = true
    return wasStale
  }

  /// Begin the drag. False when the button is already up, nothing was
  /// pressed, or a drag is running. `currentOrigin` is the panel's origin now:
  /// a `set_rect` may have moved the window between the press and this call,
  /// and the drag must continue from there instead of jumping back.
  mutating func start(currentOrigin: CGPoint) -> Bool {
    guard buttonDown, anchorMouse != nil, anchorOrigin != nil, !active else { return false }
    anchorOrigin = currentOrigin
    active = true
    return true
  }

  /// The window origin for the pointer at `mouse`; nil unless a drag runs.
  func origin(for mouse: CGPoint) -> CGPoint? {
    guard active, let anchorMouse, let anchorOrigin else { return nil }
    return CGPoint(
      x: anchorOrigin.x + (mouse.x - anchorMouse.x),
      y: anchorOrigin.y + (mouse.y - anchorMouse.y))
  }

  /// The button went up. True exactly once per started drag: the caller sends
  /// `drag_ended` then.
  mutating func mouseUp() -> Bool {
    buttonDown = false
    let wasActive = active
    active = false
    return wasActive
  }

  /// Teardown: ends a running drag like a button release.
  mutating func cancel() -> Bool { mouseUp() }
}
