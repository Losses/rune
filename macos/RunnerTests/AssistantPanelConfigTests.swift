import AppKit
import XCTest

@testable import Rune

/// S6: the panel's window configuration. Never creates a visible window.
@MainActor
final class AssistantPanelConfigTests: XCTestCase {
  func testCollectionBehaviorFloatsOverFullScreenSpaces() {
    let behavior = AssistantPanel().collectionBehavior
    XCTAssertTrue(behavior.contains(.canJoinAllSpaces))
    XCTAssertTrue(behavior.contains(.transient))
    XCTAssertTrue(behavior.contains(.ignoresCycle))
    XCTAssertFalse(behavior.contains(.managed))
    XCTAssertFalse(behavior.contains(.fullScreenAuxiliary))
  }

  func testLevelAndMovability() {
    let panel = AssistantPanel()
    XCTAssertEqual(panel.level, .floating)
    XCTAssertFalse(panel.isMovable)
    XCTAssertFalse(panel.isMovableByWindowBackground)
  }

  func testPanelNeverActivatesOrDrawsItself() {
    let panel = AssistantPanel()
    XCTAssertFalse(panel.hidesOnDeactivate)
    XCTAssertTrue(panel.canBecomeKey)
    XCTAssertFalse(panel.canBecomeMain)
    XCTAssertFalse(panel.isOpaque)
    XCTAssertFalse(panel.hasShadow)
    XCTAssertTrue(panel.styleMask.contains(.nonactivatingPanel))
  }

  func testContentViewStartsWithAnEmptyMask() {
    let view = AssistantContentView(frame: NSRect(x: 0, y: 0, width: 340, height: 360))
    XCTAssertTrue(view.wantsLayer)
    XCTAssertTrue(view.layer?.mask === view.maskLayer)
    XCTAssertTrue(view.maskLayer.path?.isEmpty ?? false)
  }

  func testInputRectsBecomeTheMaskPath() {
    let view = AssistantContentView(frame: NSRect(x: 0, y: 0, width: 340, height: 360))
    view.setInputRects([CGRect(x: 100, y: 20, width: 50, height: 40)])
    XCTAssertEqual(
      view.maskLayer.path?.boundingBoxOfPath, CGRect(x: 88, y: 288, width: 74, height: 64))
    view.setInputRects([])
    XCTAssertTrue(view.maskLayer.path?.isEmpty ?? false)
  }
}
