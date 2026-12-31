import AppKit
import Cocoa
@preconcurrency import FlutterMacOS
import Metal
import bitsdojo_window_macos

class MainFlutterWindow: BitsdojoWindow {
  override func bitsdojo_window_configure() -> UInt {
    return BDW_CUSTOM_FRAME | BDW_HIDE_ON_STARTUP
  }

  nonisolated override func awakeFromNib() {
    // Main-window nib loading is synchronous on the main thread.
    MainActor.assumeIsolated {
      if CommandLine.arguments.contains("--assistant-window") {
        // The assistant child boots its own panel in AppDelegate; creating a
        // FlutterViewController here would start a second engine view.
        self.orderOut(nil)
      } else {
        configureFlutterWindow()
      }
    }

    super.awakeFromNib()
  }

  private var menuChannel: FlutterMethodChannel?

  @IBAction private func showRuneSettings(_ sender: Any?) {
    menuChannel?.invokeMethod("showSettings", arguments: nil)
  }

  private func configureFlutterWindow() {
    let flutterViewController = FlutterViewController.init()
    let windowFrame = self.frame
    self.contentViewController = flutterViewController
    self.setFrame(windowFrame, display: true)

    menuChannel = FlutterMethodChannel(
      name: "ci.not.rune/menu",
      binaryMessenger: flutterViewController.engine.binaryMessenger)

    let windowControlButtonChannel = FlutterMethodChannel(
      name: "not.ci.rune/window_control_button",
      binaryMessenger: flutterViewController.engine.binaryMessenger)
    windowControlButtonChannel.setMethodCallHandler { (call, result) in
      switch call.method {
      case "set_vertical":
        WindowButtonPositioner.shared.setVertical()
        result(nil)
      case "set_hide":
        WindowButtonPositioner.shared.setHide()
        result(nil)
      case "set_show":
        WindowButtonPositioner.shared.setShow()
        result(nil)
      default:
        result(FlutterMethodNotImplemented)
      }
    }

    // Apple Music plays through MusicKit here. Dart only passes the hub's batches and events on.
    AppleMusicHost.shared.attach(messenger: flutterViewController.engine.binaryMessenger)
    // Rune's volume control moves the system volume while a platform host plays.
    SystemVolume.shared.attach(messenger: flutterViewController.engine.binaryMessenger)

    let gpuInfoChannel = FlutterMethodChannel(
      name: "ci.not.rune/gpu_info",
      binaryMessenger: flutterViewController.engine.binaryMessenger)
    gpuInfoChannel.setMethodCallHandler { [weak self] (call, result) in
      guard call.method == "getRendererGpu" else {
        result(FlutterMethodNotImplemented)
        return
      }
      MainActor.assumeIsolated {
        if let screen = self?.screen ?? NSScreen.main,
           let displayID = screen.deviceDescription[NSDeviceDescriptionKey("NSScreenNumber")] as? CGDirectDisplayID,
           let device = CGDirectDisplayCopyCurrentMetalDevice(displayID) {
          result(device.name)
        } else {
          result(MTLCreateSystemDefaultDevice()?.name)
        }
      }
    }

    RegisterGeneratedPlugins(registry: flutterViewController)

    WindowButtonPositioner.shared.prepare(window: self)
  }
}

@MainActor
class WindowButtonPositioner: NSObject {
  static let shared = WindowButtonPositioner()

  var mainFlutterWindow: NSWindow? = nil
  private var superviewObservation: NSKeyValueObservation?

  private override init() {}

  nonisolated deinit {
    // The KVO token invalidates itself; notification cleanup needs no AppKit access.
    NotificationCenter.default.removeObserver(self)
  }

  func addSuperviewObserver() {
    guard let window = mainFlutterWindow else { return }
    let button = window.standardWindowButton(.miniaturizeButton)
    superviewObservation = button?.observe(\.superview, options: [.new, .old]) { [weak self] _, _ in
      // AppKit view changes deliver KVO synchronously on the main thread.
      MainActor.assumeIsolated {
        self?.setVertical()
      }
    }
  }

  func removeSuperviewObserver() {
    superviewObservation?.invalidate()
    superviewObservation = nil
  }

  func prepare(window: NSWindow) {
    self.mainFlutterWindow = window

    NotificationCenter.default.addObserver(
      self,
      selector: #selector(windowWillEnterFullScreen),
      name: NSWindow.willEnterFullScreenNotification,
      object: window)

    NotificationCenter.default.addObserver(
      self,
      selector: #selector(windowDidExitFullScreen),
      name: NSWindow.didExitFullScreenNotification,
      object: window)

    NotificationCenter.default.addObserver(
      self,
      selector: #selector(windowWillBeginSheet),
      name: NSWindow.willBeginSheetNotification,
      object: window)

    NotificationCenter.default.addObserver(
      self,
      selector: #selector(windowDidEndSheet),
      name: NSWindow.didEndSheetNotification,
      object: window)

    addSuperviewObserver()
  }

  @objc private func windowWillEnterFullScreen(_ notification: Notification) {
    removeSuperviewObserver()
  }

  @objc private func windowDidExitFullScreen(_ notification: Notification) {
    addSuperviewObserver()
    setVertical()
  }

  @objc private func windowWillBeginSheet(_ notification: Notification) {
    setVertical()
  }

  @objc private func windowDidEndSheet(_ notification: Notification) {
    setVertical()
  }

  func setHide() {
    mainFlutterWindow?.standardWindowButton(.closeButton)?.isHidden = true
    mainFlutterWindow?.standardWindowButton(.miniaturizeButton)?.isHidden = true
    mainFlutterWindow?.standardWindowButton(.zoomButton)?.isHidden = true
  }

  func setShow() {
    mainFlutterWindow?.standardWindowButton(.closeButton)?.isHidden = false
    mainFlutterWindow?.standardWindowButton(.miniaturizeButton)?.isHidden = false
    mainFlutterWindow?.standardWindowButton(.zoomButton)?.isHidden = false
  }

  func setVertical() {
    overrideStandardWindowButtonPosition(buttonType: .closeButton, offset: .init(x: 8, y: 8))
    overrideStandardWindowButtonPosition(buttonType: .miniaturizeButton, offset: .init(x: 8, y: 28))
    overrideStandardWindowButtonPosition(buttonType: .zoomButton, offset: .init(x: 8, y: 48))
  }

  func overrideStandardWindowButtonPosition(
    buttonType: NSWindow.ButtonType, offset: CGPoint
  ) {
    guard let window = mainFlutterWindow,
      let standardWindowButton = window.standardWindowButton(buttonType)
    else {
      return
    }

    if standardWindowButton.superview != window.contentView {
      standardWindowButton.removeFromSuperview()
    } else {
      return
    }

    guard let contentView: NSView = window.contentView else {
      return
    }

    contentView.addSubview(standardWindowButton)
    standardWindowButton.translatesAutoresizingMaskIntoConstraints = false
    standardWindowButton.wantsLayer = true

    NSLayoutConstraint.activate([
      standardWindowButton.leadingAnchor.constraint(
        equalTo: contentView.leadingAnchor, constant: offset.x),
      standardWindowButton.topAnchor.constraint(
        equalTo: contentView.topAnchor, constant: offset.y),
    ])
  }
}
