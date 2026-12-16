import AppKit
import IOSurface
import XCTest

@testable import Rune

/// S7: does the click-through mask pass pointer hits through a panel whose
/// content is a full-size IOSurface under an `isOpaque` view, like Flutter's?
///
/// Opt-in: set `RUNE_WINDOWSERVER_TESTS=1`. It puts two windows on the main
/// screen for about a second, so it is skipped by default.
@MainActor
final class AssistantWindowServerTests: XCTestCase {
  /// Stands in for `FlutterView`, which returns YES from `isOpaque`.
  private final class OpaqueSubView: NSView {
    override var isOpaque: Bool { true }
  }

  private let size = CGSize(width: 340, height: 360)
  private var windows: [NSWindow] = []

  override func setUpWithError() throws {
    try XCTSkipUnless(
      ProcessInfo.processInfo.environment["RUNE_WINDOWSERVER_TESTS"] == "1",
      "Set RUNE_WINDOWSERVER_TESTS=1 to run the WindowServer hit tests.")
  }

  override func tearDown() async throws {
    for window in windows { window.orderOut(nil) }
    windows.removeAll()
  }

  /// A BGRA surface, the left half opaque white and the right half clear.
  private func halfOpaqueSurface() throws -> IOSurface {
    let properties: [IOSurfacePropertyKey: Any] = [
      .width: Int(size.width), .height: Int(size.height),
      .bytesPerElement: 4, .pixelFormat: 0x4247_5241,  // 'BGRA'
    ]
    let surface = try XCTUnwrap(IOSurface(properties: properties))
    surface.lock(options: [], seed: nil)
    defer { surface.unlock(options: [], seed: nil) }
    let base = surface.baseAddress.assumingMemoryBound(to: UInt8.self)
    for y in 0..<Int(size.height) {
      for x in 0..<Int(size.width) {
        let value: UInt8 = x < Int(size.width) / 2 ? 255 : 0
        let pixel = base + y * surface.bytesPerRow + x * 4
        pixel[0] = value
        pixel[1] = value
        pixel[2] = value
        pixel[3] = value
      }
    }
    return surface
  }

  /// A backstop window and an `AssistantPanel` stacked at the same place.
  private func stage() throws -> (backstop: NSWindow, panel: AssistantPanel, view: AssistantContentView) {
    let frame = NSRect(origin: CGPoint(x: 200, y: 200), size: size)
    let backstop = NSWindow(
      contentRect: frame, styleMask: [.borderless], backing: .buffered, defer: false)
    backstop.backgroundColor = .red
    backstop.isOpaque = true
    backstop.isReleasedWhenClosed = false
    backstop.orderFrontRegardless()

    let panel = AssistantPanel()
    panel.isReleasedWhenClosed = false
    let content = AssistantContentView(frame: NSRect(origin: .zero, size: size))
    let flutterLike = OpaqueSubView(frame: content.bounds)
    flutterLike.wantsLayer = true
    flutterLike.layer?.contents = try halfOpaqueSurface()
    content.addSubview(flutterLike)
    panel.contentView = content
    panel.setFrame(frame, display: false)
    panel.orderFrontRegardless()
    windows = [backstop, panel]
    // Let Core Animation commit before WindowServer is asked.
    RunLoop.current.run(until: Date().addingTimeInterval(0.3))
    return (backstop, panel, content)
  }

  /// The window number WindowServer hits at the point `x`, `y` (surface-local,
  /// top-left origin).
  private func hit(atLocalX x: CGFloat, y: CGFloat) -> Int {
    let screen = CGPoint(x: 200 + x, y: 200 + (size.height - y))
    return NSWindow.windowNumber(at: screen, belowWindowWithWindowNumber: 0)
  }

  private let left = CGPoint(x: 60, y: 180)
  private let right = CGPoint(x: 280, y: 180)

  func testMaskedPanelHitsOnlyInsideTheMask() throws {
    let (backstop, panel, content) = try stage()
    content.setInputRects([CGRect(x: 0, y: 0, width: 170, height: 360)])
    RunLoop.current.run(until: Date().addingTimeInterval(0.2))
    XCTAssertEqual(hit(atLocalX: left.x, y: left.y), panel.windowNumber)
    XCTAssertEqual(hit(atLocalX: right.x, y: right.y), backstop.windowNumber)
  }

  func testMaskFollowsDynamicUpdates() throws {
    let (backstop, panel, content) = try stage()
    content.setInputRects([CGRect(x: 0, y: 0, width: 170, height: 360)])
    RunLoop.current.run(until: Date().addingTimeInterval(0.2))
    XCTAssertEqual(hit(atLocalX: left.x, y: left.y), panel.windowNumber)

    // Emptying the mask in place (no new window) must open the left half too.
    content.setInputRects([])
    RunLoop.current.run(until: Date().addingTimeInterval(0.2))
    XCTAssertEqual(hit(atLocalX: left.x, y: left.y), backstop.windowNumber)
    XCTAssertEqual(hit(atLocalX: right.x, y: right.y), backstop.windowNumber)
  }

  func testEmptyMaskPassesEverythingThrough() throws {
    let (backstop, _, _) = try stage()
    XCTAssertEqual(hit(atLocalX: left.x, y: left.y), backstop.windowNumber)
    XCTAssertEqual(hit(atLocalX: right.x, y: right.y), backstop.windowNumber)
  }
}
