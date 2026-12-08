#ifndef RUNNER_FLUTTER_WINDOW_H_
#define RUNNER_FLUTTER_WINDOW_H_

#include <flutter/dart_project.h>
#include <flutter/encodable_value.h>
#include <flutter/flutter_view_controller.h>
#include <flutter/method_channel.h>
#include <windows.h>

#include <memory>
#include <string>
#include <vector>

#include "win32_window.h"

// A window that does nothing but host a Flutter view.
class FlutterWindow : public Win32Window {
 public:
  // Creates a new FlutterWindow hosting a Flutter view running |project|.
  // When |show_on_first_frame| is false the window is never shown, for the
  // silent shader warmup that only needs the engine's GPU context.
  // When |assistant_mode| is true the window is the isolated assistant's
  // borderless panel driven by the ci.not.rune/assistant_window channel.
  explicit FlutterWindow(const flutter::DartProject& project,
                         bool show_on_first_frame = true,
                         bool assistant_mode = false);
  virtual ~FlutterWindow();

 protected:
  // Win32Window:
  bool OnCreate() override;
  void OnDestroy() override;
  LRESULT MessageHandler(HWND window, UINT const message, WPARAM const wparam,
                         LPARAM const lparam) noexcept override;

 private:
  // Handles one ci.not.rune/assistant_window method call.
  void HandleAssistantCall(
      const flutter::MethodCall<flutter::EncodableValue>& call,
      std::unique_ptr<flutter::MethodResult<flutter::EncodableValue>> result);

  // Sends an event name to the Dart side over the assistant channel.
  void SendAssistantEvent(const std::string& event);

  // The project to run.
  flutter::DartProject project_;

  // Whether the first rendered frame shows the window.
  bool show_on_first_frame_;

  // The Flutter instance hosted by this window.
  std::unique_ptr<flutter::FlutterViewController> flutter_controller_;

  // Reports the GPU used to render Rune.
  std::unique_ptr<flutter::MethodChannel<flutter::EncodableValue>>
      gpu_info_channel_;

  // Drives the isolated assistant's panel geometry and input mask.
  std::unique_ptr<flutter::MethodChannel<flutter::EncodableValue>>
      assistant_window_channel_;
};

#endif  // RUNNER_FLUTTER_WINDOW_H_
