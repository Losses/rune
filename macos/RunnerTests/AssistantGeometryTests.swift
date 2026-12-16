import CoreGraphics
import XCTest

final class AssistantGeometryTests: XCTestCase {
  // MARK: S1 coordinate flips

  func testTopLeftAndAppKitRoundTrip() {
    let appKit = CGRect(x: 2748, y: 24, width: 340, height: 360)
    let topLeft = AssistantGeometry.topLeft(appKit, primaryHeight: 982)
    XCTAssertEqual(topLeft, CGRect(x: 2748, y: 598, width: 340, height: 360))
    XCTAssertEqual(AssistantGeometry.appKit(topLeft, primaryHeight: 982), appKit)
  }

  // MARK: S2 display info

  func testDisplayInfoMixedScalesReportsPointsNotPixels() {
    let flat = AssistantGeometry.displayInfo(
      frames: [
        CGRect(x: 0, y: 0, width: 1512, height: 982),
        CGRect(x: 1512, y: 0, width: 1920, height: 1080),
      ],
      visibleFrames: [
        CGRect(x: 0, y: 0, width: 1512, height: 949),
        CGRect(x: 1512, y: 0, width: 1920, height: 1055),
      ],
      scales: [2, 1], primaryIndex: 0)
    XCTAssertEqual(
      flat,
      [
        0, 0, 1512, 982, 0, 33, 1512, 949, 2, 1,
        1512, -98, 1920, 1080, 1512, -73, 1920, 1055, 1, 0,
      ])
  }

  func testDisplayInfoScreenAbovePrimaryHasNegativeTopLeftY() {
    let flat = AssistantGeometry.displayInfo(
      frames: [
        CGRect(x: 0, y: 0, width: 1512, height: 982),
        CGRect(x: 0, y: 982, width: 1920, height: 1080),
      ],
      visibleFrames: [
        CGRect(x: 0, y: 0, width: 1512, height: 949),
        CGRect(x: 0, y: 982, width: 1920, height: 1055),
      ],
      scales: [2, 1], primaryIndex: 0)
    XCTAssertEqual(flat[11], -1080)  // second screen's top-left y
    XCTAssertEqual(flat[19], 0)
    XCTAssertEqual(flat[9], 1)
    XCTAssertEqual(flat[8], 2)
    XCTAssertEqual(flat[18], 1)
  }

  func testDisplayInfoEmptyWhenPrimaryMissing() {
    XCTAssertEqual(
      AssistantGeometry.displayInfo(frames: [], visibleFrames: [], scales: [], primaryIndex: 0), [])
  }

  // MARK: S3 clamping (same table as Dart's clampRectToArea tests)

  func testClampedOrigin() {
    let area = CGRect(x: 100, y: 50, width: 1000, height: 800)  // AppKit, maxY = 850
    let size = CGSize(width: 340, height: 360)
    func clamp(_ x: CGFloat, _ y: CGFloat) -> CGPoint {
      AssistantGeometry.clampedOrigin(CGPoint(x: x, y: y), size: size, in: area)
    }
    XCTAssertEqual(clamp(300, 200), CGPoint(x: 300, y: 200))  // inside: untouched
    XCTAssertEqual(clamp(900, 200), CGPoint(x: 760, y: 200))  // past right
    XCTAssertEqual(clamp(300, 600), CGPoint(x: 300, y: 490))  // past top
    XCTAssertEqual(clamp(0, 200), CGPoint(x: 100, y: 200))  // past left
    XCTAssertEqual(clamp(300, 0), CGPoint(x: 300, y: 50))  // past bottom
  }

  func testClampedOriginOversizeKeepsLeftAndTop() {
    let area = CGRect(x: 10, y: 20, width: 200, height: 100)
    let origin = AssistantGeometry.clampedOrigin(
      CGPoint(x: 500, y: -500), size: CGSize(width: 340, height: 360), in: area)
    XCTAssertEqual(origin.x, 10)
    XCTAssertEqual(origin.y, 120 - 360)  // top edge (maxY) stays aligned
  }

  // MARK: S4 screen lookup

  func testScreenIndex() {
    let frames = [
      CGRect(x: 0, y: 0, width: 1000, height: 800),
      CGRect(x: 1100, y: 0, width: 1000, height: 800),
    ]
    XCTAssertEqual(AssistantGeometry.screenIndex(for: CGPoint(x: 50, y: 50), frames: frames), 0)
    XCTAssertEqual(AssistantGeometry.screenIndex(for: CGPoint(x: 1500, y: 50), frames: frames), 1)
    // In the gap: nearest wins.
    XCTAssertEqual(AssistantGeometry.screenIndex(for: CGPoint(x: 1010, y: 400), frames: frames), 0)
    XCTAssertEqual(AssistantGeometry.screenIndex(for: CGPoint(x: 1090, y: 400), frames: frames), 1)
    XCTAssertNil(AssistantGeometry.screenIndex(for: .zero, frames: []))
  }

  // MARK: S5 drag session

  func testDragSessionLifecycle() {
    var session = AssistantDragSession()
    XCTAssertFalse(session.start(currentOrigin: .zero))  // nothing pressed
    XCTAssertFalse(session.mouseUp())

    session.mouseDown(mouse: CGPoint(x: 100, y: 100), origin: CGPoint(x: 10, y: 20))
    XCTAssertNil(session.origin(for: CGPoint(x: 150, y: 90)))  // not started yet
    XCTAssertTrue(session.start(currentOrigin: CGPoint(x: 10, y: 20)))
    XCTAssertFalse(session.start(currentOrigin: CGPoint(x: 10, y: 20)))  // already running
    XCTAssertEqual(session.origin(for: CGPoint(x: 150, y: 90)), CGPoint(x: 60, y: 10))
    XCTAssertTrue(session.mouseUp())  // exactly one end
    XCTAssertFalse(session.mouseUp())
    XCTAssertNil(session.origin(for: CGPoint(x: 150, y: 90)))
  }

  func testDragSessionStartAfterReleaseFails() {
    var session = AssistantDragSession()
    session.mouseDown(mouse: .zero, origin: .zero)
    XCTAssertFalse(session.mouseUp())  // released before start_drag arrived
    XCTAssertFalse(session.start(currentOrigin: .zero))
  }

  func testDragSessionStaleActiveIsClosedOnceThenANewDragStarts() {
    var session = AssistantDragSession()
    XCTAssertFalse(session.mouseDown(mouse: CGPoint(x: 10, y: 10), origin: .zero))
    XCTAssertTrue(session.start(currentOrigin: .zero))
    // The release was lost: the next press reports the stale drag once (the
    // host sends its one `drag_ended`) and records the new anchor.
    XCTAssertTrue(session.mouseDown(mouse: CGPoint(x: 100, y: 100), origin: CGPoint(x: 50, y: 50)))
    XCTAssertFalse(session.active)
    XCTAssertTrue(session.start(currentOrigin: CGPoint(x: 50, y: 50)))
    XCTAssertEqual(session.origin(for: CGPoint(x: 110, y: 90)), CGPoint(x: 60, y: 40))
    XCTAssertTrue(session.mouseUp())
    XCTAssertFalse(session.mouseUp())
  }

  func testDragSessionContinuesFromAWindowMovedAfterThePress() {
    var session = AssistantDragSession()
    session.mouseDown(mouse: CGPoint(x: 100, y: 100), origin: CGPoint(x: 10, y: 20))
    // A command `set_rect` moved the window before `start_drag` arrived.
    XCTAssertTrue(session.start(currentOrigin: CGPoint(x: 300, y: 200)))
    XCTAssertEqual(session.anchorOrigin, CGPoint(x: 300, y: 200))
    XCTAssertEqual(session.origin(for: CGPoint(x: 110, y: 95)), CGPoint(x: 310, y: 195))
  }

  func testDragSessionStartIsRefusedOnceTheButtonIsUp() {
    var session = AssistantDragSession()
    session.mouseDown(mouse: .zero, origin: .zero)
    XCTAssertFalse(session.mouseUp())
    XCTAssertFalse(session.buttonDown)
    XCTAssertFalse(session.start(currentOrigin: .zero))
    XCTAssertFalse(session.active)
  }

  func testDragSessionCancelEndsARunningDrag() {
    var session = AssistantDragSession()
    session.mouseDown(mouse: .zero, origin: .zero)
    XCTAssertTrue(session.start(currentOrigin: .zero))
    XCTAssertTrue(session.cancel())
    XCTAssertFalse(session.cancel())
  }

  // MARK: Click-through mask

  func testMaskPathFlipsTopLeftRectsIntoLayerCoordinates() {
    let bounds = CGRect(x: 0, y: 0, width: 340, height: 360)
    let path = AssistantGeometry.maskPath(
      fromTopLeftRects: [CGRect(x: 100, y: 20, width: 50, height: 40)],
      inBounds: bounds, outset: 0)
    // Top-left y 20..60 is layer y 360-60 .. 360-20 = 300..340.
    XCTAssertEqual(path.boundingBoxOfPath, CGRect(x: 100, y: 300, width: 50, height: 40))
    XCTAssertTrue(path.contains(CGPoint(x: 120, y: 320)))
    XCTAssertFalse(path.contains(CGPoint(x: 120, y: 20)))
  }

  func testMaskPathGrowsEachRectByTwelvePoints() {
    let bounds = CGRect(x: 0, y: 0, width: 340, height: 360)
    let path = AssistantGeometry.maskPath(
      fromTopLeftRects: [CGRect(x: 100, y: 100, width: 50, height: 40)], inBounds: bounds)
    XCTAssertEqual(AssistantGeometry.maskOutset, 12)
    XCTAssertEqual(path.boundingBoxOfPath, CGRect(x: 88, y: 208, width: 74, height: 64))
  }

  func testMaskPathIsCutToBounds() {
    let bounds = CGRect(x: 0, y: 0, width: 340, height: 360)
    let path = AssistantGeometry.maskPath(
      fromTopLeftRects: [CGRect(x: 0, y: 330, width: 340, height: 30)], inBounds: bounds)
    XCTAssertEqual(path.boundingBoxOfPath, CGRect(x: 0, y: 0, width: 340, height: 42))
  }

  func testMaskPathEmptyListAndDegenerateRectsGiveEmptyPath() {
    let bounds = CGRect(x: 0, y: 0, width: 340, height: 360)
    XCTAssertTrue(AssistantGeometry.maskPath(fromTopLeftRects: [], inBounds: bounds).isEmpty)
    XCTAssertTrue(
      AssistantGeometry.maskPath(
        fromTopLeftRects: [CGRect(x: 10, y: 10, width: 0, height: 20)], inBounds: bounds
      ).isEmpty)
    XCTAssertTrue(
      AssistantGeometry.maskPath(
        fromTopLeftRects: [CGRect(x: 1000, y: 1000, width: 20, height: 20)], inBounds: bounds
      ).isEmpty)
  }
}
