@preconcurrency import Flutter
import Metal
import UIKit
import UserNotifications

@objc(SceneDelegate)
class SceneDelegate: FlutterSceneDelegate {}

@main
@objc class AppDelegate: FlutterAppDelegate, @preconcurrency FlutterImplicitEngineDelegate {
  // Flutter invokes this delegate on the main thread, but its protocol is not actor-annotated.
  @MainActor
  func didInitializeImplicitFlutterEngine(_ engineBridge: FlutterImplicitEngineBridge) {
    GeneratedPluginRegistrant.register(with: engineBridge.pluginRegistry)

    let channel = FlutterMethodChannel(
      name: "not.ci.rune/ios_file_selector",
      binaryMessenger: engineBridge.applicationRegistrar.messenger())
    channel.setMethodCallHandler({ (call: FlutterMethodCall, result: @escaping FlutterResult) in
      if call.method == "get_directory_path" {
        FileSelector.shared.getDirectoryPath(result: result)
      } else {
        result(FlutterMethodNotImplemented)
      }
    })

    // Apple Music plays through MusicKit here. Dart only passes the hub's batches and events on.
    AppleMusicHost.shared.attach(messenger: engineBridge.applicationRegistrar.messenger())
    // Rune's volume control moves the system volume while a platform host plays.
    SystemVolume.shared.attach(messenger: engineBridge.applicationRegistrar.messenger())
    SystemVolume.shared.registerView(with: engineBridge.applicationRegistrar)
    registerPeerSyncNotifications(messenger: engineBridge.applicationRegistrar.messenger())

    let gpuInfoChannel = FlutterMethodChannel(
      name: "ci.not.rune/gpu_info",
      binaryMessenger: engineBridge.applicationRegistrar.messenger())
    gpuInfoChannel.setMethodCallHandler { (call, result) in
      if call.method == "getRendererGpu" {
        result(MTLCreateSystemDefaultDevice()?.name)
      } else {
        result(FlutterMethodNotImplemented)
      }
    }
  }

  /// Routes background replica sync notices to Notification Center.
  @MainActor
  private func registerPeerSyncNotifications(messenger: FlutterBinaryMessenger) {
    let channel = FlutterMethodChannel(name: "ci.not.rune/peer_sync_notification", binaryMessenger: messenger)
    let center = UNUserNotificationCenter.current()
    let identifier = "rune.peer_library_sync"

    // A previous process may have ended before removing its notice.
    center.removePendingNotificationRequests(withIdentifiers: [identifier])
    center.removeDeliveredNotifications(withIdentifiers: [identifier])

    // A fixed identifier lets Flutter replace and remove this notice.
    channel.setMethodCallHandler { call, result in
      Task { @MainActor in
        do {
          switch call.method {
          case "requestPermission":
            _ = try await center.requestAuthorization(options: [.alert, .provisional])

          // Notification Center delivers the status quietly on provisional authorization.
          case "show":
            guard let title = call.arguments as? String else {
              result(FlutterError(code: "sync_notification_title", message: "Missing notification title", details: nil))
              return
            }
            let status = await center.notificationSettings().authorizationStatus
            guard status == .authorized || status == .provisional else {
              result(false)
              return
            }
            let content = UNMutableNotificationContent()
            content.title = title
            try await center.add(UNNotificationRequest(identifier: identifier, content: content, trigger: nil))
            result(true)
            return

          // Clear both queued and delivered notices when sync is no longer visible.
          case "hide":
            center.removePendingNotificationRequests(withIdentifiers: [identifier])
            center.removeDeliveredNotifications(withIdentifiers: [identifier])
          default:
            result(FlutterMethodNotImplemented)
            return
          }
          result(nil)
        } catch {
          result(FlutterError(code: "sync_notification", message: error.localizedDescription, details: nil))
        }
      }
    }
  }
}

@MainActor
class FileSelector: NSObject, UIDocumentPickerDelegate {
  static let shared = FileSelector()

  private var result: FlutterResult?
  // The picker that answers `result`. A picker it replaced may still call back, and is ignored.
  private weak var picker: UIDocumentPickerViewController?

  private override init() {}
  
  func getDirectoryPath(result: @escaping FlutterResult) {
    // An earlier call still waiting is answered as cancelled, so no caller waits forever, and its
    // picker goes away, so it cannot answer this call.
    finish(with: nil)
    picker?.dismiss(animated: false)

    let activeWindow = UIApplication.shared.connectedScenes
      .compactMap { $0 as? UIWindowScene }
      .filter { $0.activationState == .foregroundActive }
      .flatMap { $0.windows }
      .first { $0.isKeyWindow }
    guard let viewController = activeWindow?.rootViewController else {
      result(FlutterError(code: "no_active_window", message: "No active window for the directory picker", details: nil))
      return
    }

    self.result = result

    let documentPicker = UIDocumentPickerViewController(forOpeningContentTypes: [.folder])
    documentPicker.delegate = self
    documentPicker.allowsMultipleSelection = false
    picker = documentPicker

    // present(_:) on a controller that is already presenting does nothing, so
    // the picker goes on top of whatever is shown.
    var presenter = viewController
    while let presented = presenter.presentedViewController {
      presenter = presented
    }
    presenter.present(documentPicker, animated: true)
  }

  func documentPicker(_ controller: UIDocumentPickerViewController, didPickDocumentsAt urls: [URL]) {
    guard controller === picker else { return }
    _ = urls.first?.startAccessingSecurityScopedResource()
    finish(with: urls.first?.path)
  }

  func documentPickerWasCancelled(_ controller: UIDocumentPickerViewController) {
    guard controller === picker else { return }
    finish(with: nil)
  }

  /// Answers the waiting call once.
  private func finish(with path: String?) {
    let result = self.result
    self.result = nil
    result?(path)
  }
}
