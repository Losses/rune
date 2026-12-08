import AppKit
@preconcurrency import FlutterMacOS

/// The isolated assistant's window: a borderless, non-activating, transparent
/// panel that floats above other windows on every Space without taking focus
/// from the main Rune window.
@MainActor
class AssistantPanel: NSPanel {
  init() {
    super.init(
      contentRect: NSRect(x: 0, y: 0, width: 340, height: 360),
      styleMask: [.borderless, .nonactivatingPanel],
      backing: .buffered,
      defer: false)
    isFloatingPanel = true
    level = .floating
    collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary, .ignoresCycle]
    isOpaque = false
    backgroundColor = .clear
    hasShadow = false
    isMovableByWindowBackground = false
    hidesOnDeactivate = false
    animationBehavior = .none
  }

  override var canBecomeKey: Bool { true }
  override var canBecomeMain: Bool { false }
}

/// The panel's content view: pointer events land only inside the input rects
/// the Dart side reports (the sheep's silhouette and the open bubble); the
/// transparent remainder clicks through to the windows below.
@MainActor
class AssistantContentView: NSView {
  /// Surface-local logical rects with a top-left origin.
  var inputRects: [NSRect] = []

  override func hitTest(_ point: NSPoint) -> NSView? {
    let local = convert(point, from: superview)
    let topLeft = NSPoint(x: local.x, y: bounds.height - local.y)
    if !inputRects.contains(where: { $0.contains(topLeft) }) {
      return nil
    }
    return super.hitTest(point)
  }
}

/// Owns the assistant child's panel, Flutter view controller and runner
/// channel. All geometry crosses the channel in logical pixels with a
/// top-left origin; NSScreen reports points with a bottom-left origin, so the
/// primary screen's height flips the y axis on the way in and out.
@MainActor
class AssistantWindowHost {
  static let shared = AssistantWindowHost()

  private var panel: AssistantPanel?
  private var controller: FlutterViewController?
  private var channel: FlutterMethodChannel?
  private var contentView: AssistantContentView?

  private init() {}

  func boot() {
    let panel = AssistantPanel()
    let project = FlutterDartProject()
    project.dartEntrypointArguments = Array(CommandLine.arguments.dropFirst())
    let engine = FlutterEngine(name: "rune-assistant", project: project)
    engine.run(withEntrypoint: nil)
    let controller = FlutterViewController(engine: engine, nibName: nil, bundle: nil)
    controller.backgroundColor = NSColor.clear

    let contentView = AssistantContentView()
    contentView.autoresizingMask = [.width, .height]
    contentView.frame = NSRect(x: 0, y: 0, width: 340, height: 360)
    controller.view.autoresizingMask = [.width, .height]
    controller.view.frame = contentView.bounds
    contentView.addSubview(controller.view)
    panel.contentView = contentView

    RegisterGeneratedPlugins(registry: controller)

    let channel = FlutterMethodChannel(
      name: "ci.not.rune/assistant_window",
      binaryMessenger: controller.engine.binaryMessenger)
    channel.setMethodCallHandler { [weak self] call, result in
      // The engine delivers method calls on the main thread.
      MainActor.assumeIsolated {
        self?.handle(call, result: result)
      }
    }

    self.panel = panel
    self.controller = controller
    self.channel = channel
    self.contentView = contentView

    NotificationCenter.default.addObserver(
      forName: NSWindow.didResignKeyNotification, object: panel, queue: .main
    ) { [weak self] _ in
      MainActor.assumeIsolated {
        self?.send("window_blurred")
      }
    }
    NotificationCenter.default.addObserver(
      forName: NSApplication.didChangeScreenParametersNotification,
      object: nil, queue: .main
    ) { [weak self] _ in
      MainActor.assumeIsolated {
        self?.send("displays_changed")
      }
    }
  }

  private func send(_ event: String) {
    channel?.invokeMethod(event, arguments: nil)
  }

  /// The primary screen's height: the origin every screen's bottom-left frame
  /// flips around.
  private var primaryHeight: CGFloat {
    NSScreen.screens.first?.frame.height ?? 0
  }

  private func handle(_ call: FlutterMethodCall, result: @escaping FlutterResult) {
    let args = (call.arguments as? [Any])?.compactMap { ($0 as? NSNumber)?.doubleValue } ?? []
    switch call.method {
    case "display_info":
      var flat: [Double] = []
      let primary = NSScreen.screens.first
      let height = primaryHeight
      for screen in NSScreen.screens {
        let frame = screen.frame
        let work = screen.visibleFrame
        flat.append(contentsOf: [
          Double(frame.minX), Double(height - frame.maxY),
          Double(frame.width), Double(frame.height),
          Double(work.minX), Double(height - work.maxY),
          Double(work.width), Double(work.height),
          Double(screen.backingScaleFactor),
          screen == primary ? 1.0 : 0.0,
        ])
      }
      result(flat)
    case "set_rect":
      guard args.count >= 4, let panel = panel else {
        result(nil)
        return
      }
      let rect = NSRect(
        x: args[0], y: primaryHeight - args[1] - args[3],
        width: args[2], height: args[3])
      panel.setFrame(rect, display: true)
      result(nil)
    case "set_input":
      guard let panel = panel, let contentView = contentView else {
        result(nil)
        return
      }
      var rects: [NSRect] = []
      var i = 0
      while i + 3 < args.count {
        rects.append(NSRect(x: args[i], y: args[i + 1], width: args[i + 2], height: args[i + 3]))
        i += 4
      }
      contentView.inputRects = rects
      panel.ignoresMouseEvents = rects.isEmpty
      result(nil)
    case "show_window":
      panel?.orderFrontRegardless()
      result(nil)
    case "detach":
      panel?.orderOut(nil)
      result(nil)
    default:
      result(FlutterMethodNotImplemented)
    }
  }
}