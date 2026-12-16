import AppKit
@preconcurrency import FlutterMacOS
import QuartzCore

/// The isolated assistant's window: a borderless, non-activating, transparent
/// panel that floats above other windows on every Space without taking focus
/// from the main Rune window.
///
/// Never touch this window's mouse-ignoring flag (the NSWindow property for
/// click-through), not even to set it to false: any assignment turns
/// WindowServer's hit test into all-or-nothing for the whole frame. The
/// click-through region comes from `AssistantContentView`'s layer mask.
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
    // `.transient` (with `.canJoinAllSpaces`) is what lets the panel float over
    // other apps' full-screen Spaces and keeps it out of Mission Control.
    collectionBehavior = [.canJoinAllSpaces, .transient, .ignoresCycle]
    isOpaque = false
    backgroundColor = .clear
    hasShadow = false
    // The system move is a tiling gesture; the host moves the panel itself
    // with `setFrameOrigin`.
    isMovable = false
    isMovableByWindowBackground = false
    hidesOnDeactivate = false
    animationBehavior = .none
  }

  override var canBecomeKey: Bool { true }
  override var canBecomeMain: Bool { false }
}

/// The panel's content view. Pointer events land only inside the input rects
/// the Dart side reports (the sheep's silhouette and the open bubble): they
/// become a `CAShapeLayer` mask, and WindowServer lets clicks through wherever
/// the mask is empty. The mask starts empty, so nothing blocks clicks before
/// the first `set_input`.
@MainActor
class AssistantContentView: NSView {
  let maskLayer = CAShapeLayer()
  /// Surface-local logical rects with a top-left origin.
  private(set) var inputRects: [CGRect] = []

  override init(frame frameRect: NSRect) {
    super.init(frame: frameRect)
    wantsLayer = true
    layer?.backgroundColor = NSColor.clear.cgColor
    maskLayer.fillColor = NSColor.white.cgColor
    maskLayer.path = CGMutablePath()
    layer?.mask = maskLayer
    applyMask()
  }

  required init?(coder: NSCoder) { fatalError("init(coder:) is not supported") }

  override func layout() {
    super.layout()
    applyMask()
  }

  /// Replace the input region. Rects are surface-local, top-left origin.
  func setInputRects(_ rects: [CGRect]) {
    inputRects = rects
    applyMask()
  }

  private func applyMask() {
    CATransaction.begin()
    CATransaction.setDisableActions(true)
    maskLayer.frame = bounds
    maskLayer.path = AssistantGeometry.maskPath(
      fromTopLeftRects: inputRects, inBounds: bounds, outset: AssistantGeometry.maskOutset)
    CATransaction.commit()
  }
}

/// Owns the assistant child's panel, Flutter view controller and runner
/// channel. All geometry crosses the channel in logical points with a
/// top-left origin; see `AssistantGeometry` for the flip.
///
/// While Dart runs a native drag (`start_drag` .. `drag_ended`), this class is
/// the only writer of the window position: it follows the pointer's screen
/// coordinates from a local event monitor that always returns the event
/// untouched, so Flutter still sees every press and release.
@MainActor
class AssistantWindowHost {
  static let shared = AssistantWindowHost()

  private var panel: AssistantPanel?
  private var controller: FlutterViewController?
  private var channel: FlutterMethodChannel?
  private var contentView: AssistantContentView?
  private var monitor: Any?
  private var drag = AssistantDragSession()
  /// The Dart-side id of the running native drag; echoed in `drag_ended` so
  /// Dart can ignore an end that belongs to an older drag.
  private var activeDragId: Int?
  private var observers: [NSObjectProtocol] = []

  private init() {}

  func boot() {
    let panel = AssistantPanel()
    let project = FlutterDartProject()
    project.dartEntrypointArguments = Array(CommandLine.arguments.dropFirst())
    let engine = FlutterEngine(name: "rune-assistant", project: project)
    engine.run(withEntrypoint: nil)
    let controller = FlutterViewController(engine: engine, nibName: nil, bundle: nil)
    controller.backgroundColor = NSColor.clear
    // The panel is almost never the key window; without this the sheep and
    // bubble get no hover or cursor while another app is in front.
    controller.mouseTrackingMode = .always

    let contentView = AssistantContentView(frame: NSRect(x: 0, y: 0, width: 340, height: 360))
    contentView.autoresizingMask = [.width, .height]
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

    monitor = NSEvent.addLocalMonitorForEvents(
      matching: [.leftMouseDown, .leftMouseDragged, .leftMouseUp]
    ) { [weak self] event in
      MainActor.assumeIsolated {
        self?.observe(event)
      }
      // Never swallow the event: Flutter must see the release too.
      return event
    }

    observers = [
      NotificationCenter.default.addObserver(
        forName: NSWindow.didResignKeyNotification, object: panel, queue: .main
      ) { [weak self] _ in
        MainActor.assumeIsolated {
          self?.send("window_blurred")
        }
      },
      NotificationCenter.default.addObserver(
        forName: NSApplication.didChangeScreenParametersNotification,
        object: nil, queue: .main
      ) { [weak self] _ in
        MainActor.assumeIsolated {
          self?.send("displays_changed")
        }
      },
    ]
  }

  private func send(_ event: String, arguments: Any? = nil) {
    channel?.invokeMethod(event, arguments: arguments)
  }

  /// The primary screen's height: the origin every screen's bottom-left frame
  /// flips around.
  private var primaryHeight: CGFloat {
    NSScreen.screens.first?.frame.height ?? 0
  }

  // MARK: Native drag

  private func observe(_ event: NSEvent) {
    guard let panel = panel else { return }
    switch event.type {
    case .leftMouseDown:
      if event.window === panel {
        // A release that never arrived left the last drag running: close it
        // (one `drag_ended`) before the new press takes the anchor.
        if drag.mouseDown(mouse: NSEvent.mouseLocation, origin: panel.frame.origin) {
          sendDragEnded()
        }
      }
    case .leftMouseDragged:
      if NSEvent.pressedMouseButtons & 1 == 0 {
        // The release was lost (another app took it); end the drag now.
        endDrag()
      } else {
        follow(NSEvent.mouseLocation)
      }
    case .leftMouseUp:
      endDrag()
    default:
      break
    }
  }

  /// Move the panel to where the drag puts it for the pointer at `mouse`,
  /// keeping the whole window inside the work area of the pointer's screen.
  private func follow(_ mouse: CGPoint) {
    guard let panel = panel, let proposed = drag.origin(for: mouse) else { return }
    let screens = NSScreen.screens
    guard let index = AssistantGeometry.screenIndex(for: mouse, frames: screens.map(\.frame))
    else {
      panel.setFrameOrigin(proposed)
      return
    }
    panel.setFrameOrigin(
      AssistantGeometry.clampedOrigin(
        proposed, size: panel.frame.size, in: screens[index].visibleFrame))
  }

  /// The button is up: report the final rect once if a drag was running.
  private func endDrag() {
    if drag.mouseUp() { sendDragEnded() }
  }

  private func sendDragEnded() {
    guard let panel = panel else { return }
    var arguments = currentRect(of: panel)
    if let id = activeDragId { arguments.append(Double(id)) }
    activeDragId = nil
    send("drag_ended", arguments: arguments)
  }

  /// The panel's rect as `[x, y, w, h]` in top-left logical coordinates.
  private func currentRect(of panel: AssistantPanel) -> [Double] {
    let rect = AssistantGeometry.topLeft(panel.frame, primaryHeight: primaryHeight)
    return [Double(rect.minX), Double(rect.minY), Double(rect.width), Double(rect.height)]
  }

  // MARK: Channel

  private func handle(_ call: FlutterMethodCall, result: @escaping FlutterResult) {
    let args = (call.arguments as? [Any])?.compactMap { ($0 as? NSNumber)?.doubleValue } ?? []
    switch call.method {
    case "display_info":
      let screens = NSScreen.screens
      result(
        AssistantGeometry.displayInfo(
          frames: screens.map(\.frame), visibleFrames: screens.map(\.visibleFrame),
          scales: screens.map(\.backingScaleFactor), primaryIndex: 0))
    case "set_rect":
      // While a native drag runs this host is the window's only mover.
      guard args.count >= 4, let panel = panel, !drag.active else {
        result(nil)
        return
      }
      let rect = AssistantGeometry.appKit(
        CGRect(x: args[0], y: args[1], width: args[2], height: args[3]),
        primaryHeight: primaryHeight)
      if rect.size == panel.frame.size {
        panel.setFrameOrigin(rect.origin)
      } else {
        panel.setFrame(rect, display: false)
      }
      result(nil)
    case "set_input":
      var rects: [CGRect] = []
      var i = 0
      while i + 3 < args.count {
        rects.append(CGRect(x: args[i], y: args[i + 1], width: args[i + 2], height: args[i + 3]))
        i += 4
      }
      contentView?.setInputRects(rects)
      result(nil)
    case "start_drag":
      // The button may be up by the time the call arrives (a quick click that
      // still won the pan): then there is no drag to start.
      guard NSEvent.pressedMouseButtons & 1 != 0 else {
        endDrag()
        result(false)
        return
      }
      guard let panel = panel else {
        result(false)
        return
      }
      let started = drag.start(currentOrigin: panel.frame.origin)
      if started {
        activeDragId = args.first.map { Int($0) }
        follow(NSEvent.mouseLocation)
      }
      result(started)
    case "cancel_drag":
      // Dart's watchdog gave up on `drag_ended`: close the session without a
      // `drag_ended` and hand back where the window stands.
      _ = drag.cancel()
      activeDragId = nil
      result(panel.map { currentRect(of: $0) })
    case "show_window":
      panel?.orderFrontRegardless()
      result(nil)
    case "detach":
      if drag.cancel() { sendDragEnded() }
      if let monitor = monitor {
        NSEvent.removeMonitor(monitor)
        self.monitor = nil
      }
      for observer in observers { NotificationCenter.default.removeObserver(observer) }
      observers.removeAll()
      panel?.orderOut(nil)
      result(nil)
    default:
      result(FlutterMethodNotImplemented)
    }
  }
}
