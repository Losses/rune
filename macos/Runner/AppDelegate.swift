import Cocoa
@preconcurrency import FlutterMacOS

@main
class AppDelegate: FlutterAppDelegate {
  private let assistantMode = CommandLine.arguments.contains("--assistant-window")

  nonisolated override init() {
    super.init()
  }

  override func applicationWillFinishLaunching(_ notification: Notification) {
    if assistantMode {
      // The assistant child never shows a Dock icon or takes the menu bar.
      NSApp.setActivationPolicy(.accessory)
    }
    super.applicationWillFinishLaunching(notification)
  }

  override func applicationDidFinishLaunching(_ notification: Notification) {
    if assistantMode {
      AssistantWindowHost.shared.boot()
    }
    super.applicationDidFinishLaunching(notification)
  }

  override func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool {
    return false
  }

  override func applicationShouldHandleReopen(_ sender: NSApplication, hasVisibleWindows flag: Bool) -> Bool {
    if assistantMode {
      return true
    }
    NSApp.windows.first(where: { $0 is MainFlutterWindow })?.makeKeyAndOrderFront(nil)
    return true
  }
}