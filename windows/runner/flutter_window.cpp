#include "flutter_window.h"

#include <dxgi.h>
#include <flutter/standard_method_codec.h>

#include <atomic>
#include <chrono>
#include <cmath>
#include <memory>
#include <optional>
#include <thread>

#include "flutter/generated_plugin_registrant.h"

namespace {

std::string WideToUtf8(const wchar_t* wide) {
  if (!wide || wide[0] == L'\0') {
    return "";
  }
  int size = WideCharToMultiByte(CP_UTF8, 0, wide, -1, nullptr, 0, nullptr,
                                 nullptr);
  if (size <= 1) {
    return "";
  }
  std::string utf8(static_cast<size_t>(size - 1), '\0');
  WideCharToMultiByte(CP_UTF8, 0, wide, -1, &utf8[0], size, nullptr, nullptr);
  return utf8;
}

struct RendererGpuInfo {
  std::string name;
  std::optional<uint32_t> vendor_id;
  std::optional<uint32_t> device_id;
  std::optional<uint32_t> revision;
};

RendererGpuInfo QueryRendererGpuInfo(flutter::FlutterEngine* engine) {
  static flutter::FlutterEngine* cached_engine = nullptr;
  static std::optional<RendererGpuInfo> cached_info;
  if (engine != nullptr && engine == cached_engine && cached_info.has_value()) {
    return *cached_info;
  }

  RendererGpuInfo info;
  if (engine) {
    IDXGIAdapter* adapter = nullptr;
    if (FlutterDesktopPluginRegistrarGetGraphicsAdapter(
            engine->GetRegistrarForPlugin("RuneGpuInfo"), &adapter) &&
        adapter != nullptr) {
      DXGI_ADAPTER_DESC desc{};
      HRESULT hr = adapter->GetDesc(&desc);
      adapter->Release();
      if (SUCCEEDED(hr)) {
        info.name = WideToUtf8(desc.Description);
        if (desc.VendorId != 0) {
          info.vendor_id = desc.VendorId;
        }
        if (desc.DeviceId != 0) {
          info.device_id = desc.DeviceId;
        }
        info.revision = desc.Revision;
        if (!info.name.empty() || info.vendor_id.has_value()) {
          cached_engine = engine;
          cached_info = info;
          return info;
        }
      }
    }
  }

  IDXGIFactory1* factory = nullptr;
  if (SUCCEEDED(CreateDXGIFactory1(__uuidof(IDXGIFactory1),
                                    reinterpret_cast<void**>(&factory))) &&
      factory != nullptr) {
    IDXGIAdapter1* adapter = nullptr;
    if (SUCCEEDED(factory->EnumAdapters1(0, &adapter)) && adapter != nullptr) {
      DXGI_ADAPTER_DESC1 desc{};
      HRESULT hr = adapter->GetDesc1(&desc);
      adapter->Release();
      factory->Release();
      if (SUCCEEDED(hr)) {
        info.name = WideToUtf8(desc.Description);
        if (desc.VendorId != 0) {
          info.vendor_id = desc.VendorId;
        }
        if (desc.DeviceId != 0) {
          info.device_id = desc.DeviceId;
        }
        info.revision = desc.Revision;
        if (engine != nullptr) {
          cached_engine = engine;
          cached_info = info;
        }
        return info;
      }
    } else {
      factory->Release();
    }
  }

  if (engine != nullptr) {
    cached_engine = engine;
    cached_info = info;
  }
  return info;
}

std::string QueryRendererGpu(flutter::FlutterEngine* engine) {
  return QueryRendererGpuInfo(engine).name;
}

// One monitor's geometry in physical pixels plus its DPI scale.
struct AssistantMonitor {
  RECT frame;
  RECT work;
  double scale;
  bool primary;
};

BOOL CALLBACK CollectMonitor(HMONITOR monitor, HDC, LPRECT, LPARAM data) {
  auto* monitors = reinterpret_cast<std::vector<AssistantMonitor>*>(data);
  MONITORINFO info{};
  info.cbSize = sizeof(info);
  if (GetMonitorInfo(monitor, &info)) {
    UINT dpi = FlutterDesktopGetDpiForMonitor(monitor);
    monitors->push_back({info.rcMonitor, info.rcWork, dpi / 96.0,
                         (info.dwFlags & MONITORINFOF_PRIMARY) != 0});
  }
  return TRUE;
}

std::vector<AssistantMonitor> EnumerateAssistantMonitors() {
  std::vector<AssistantMonitor> monitors;
  EnumDisplayMonitors(nullptr, nullptr, CollectMonitor,
                      reinterpret_cast<LPARAM>(&monitors));
  return monitors;
}

// The channel passes plain lists of numbers; Dart doubles may arrive as
// integers when they hold whole values.
std::vector<double> AssistantDoubleArgs(const flutter::EncodableValue* args) {
  std::vector<double> values;
  if (!args) {
    return values;
  }
  if (auto* list = std::get_if<flutter::EncodableList>(args)) {
    for (const auto& value : *list) {
      if (auto* d = std::get_if<double>(&value)) {
        values.push_back(*d);
      } else if (auto* i32 = std::get_if<int32_t>(&value)) {
        values.push_back(*i32);
      } else if (auto* i64 = std::get_if<int64_t>(&value)) {
        values.push_back(static_cast<double>(*i64));
      }
    }
  }
  return values;
}

double MonitorScaleForWindow(HWND window) {
  HMONITOR monitor = MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST);
  return FlutterDesktopGetDpiForMonitor(monitor) / 96.0;
}

}  // namespace

FlutterWindow::FlutterWindow(const flutter::DartProject& project,
                             bool show_on_first_frame, bool assistant_mode)
    : project_(project), show_on_first_frame_(show_on_first_frame) {
  assistant_mode_ = assistant_mode;
}

FlutterWindow::~FlutterWindow() {}

bool FlutterWindow::OnCreate() {
  if (!Win32Window::OnCreate()) {
    return false;
  }

  RECT frame = GetClientArea();

  // The size here must match the window dimensions to avoid unnecessary surface
  // creation / destruction in the startup path.
  flutter_controller_ = std::make_unique<flutter::FlutterViewController>(
      frame.right - frame.left, frame.bottom - frame.top, project_);
  // Ensure that basic setup of the controller was successful.
  if (!flutter_controller_->engine() || !flutter_controller_->view()) {
    return false;
  }

  if (assistant_mode_) {
    // The assistant child never talks to Rust or platform plugins; only the
    // window channel is wired up.
    assistant_window_channel_ =
        std::make_unique<flutter::MethodChannel<flutter::EncodableValue>>(
            flutter_controller_->engine()->messenger(),
            "ci.not.rune/assistant_window",
            &flutter::StandardMethodCodec::GetInstance());
    assistant_window_channel_->SetMethodCallHandler(
        [this](const flutter::MethodCall<flutter::EncodableValue>& call,
               std::unique_ptr<flutter::MethodResult<flutter::EncodableValue>>
                   result) { HandleAssistantCall(call, std::move(result)); });
    SetChildContent(flutter_controller_->view()->GetNativeWindow());
    return true;
  }

  RegisterPlugins(flutter_controller_->engine());

  gpu_info_channel_ =
      std::make_unique<flutter::MethodChannel<flutter::EncodableValue>>(
          flutter_controller_->engine()->messenger(), "ci.not.rune/gpu_info",
          &flutter::StandardMethodCodec::GetInstance());
  gpu_info_channel_->SetMethodCallHandler(
      [this](const flutter::MethodCall<flutter::EncodableValue>& call,
             std::unique_ptr<flutter::MethodResult<flutter::EncodableValue>>
                 result) {
        if (call.method_name() == "getRendererGpu") {
          std::string gpu = QueryRendererGpu(flutter_controller_->engine());
          if (gpu.empty()) {
            result->Success(flutter::EncodableValue());
          } else {
            result->Success(flutter::EncodableValue(gpu));
          }
        } else if (call.method_name() == "getRendererGpuInfo") {
          RendererGpuInfo info =
              QueryRendererGpuInfo(flutter_controller_->engine());
          if (info.name.empty() && !info.vendor_id.has_value() &&
              !info.device_id.has_value()) {
            result->Success(flutter::EncodableValue());
          } else {
            flutter::EncodableMap map;
            map[flutter::EncodableValue("name")] =
                info.name.empty() ? flutter::EncodableValue()
                                  : flutter::EncodableValue(info.name);
            map[flutter::EncodableValue("vendorId")] =
                info.vendor_id.has_value()
                    ? flutter::EncodableValue(
                          static_cast<int32_t>(*info.vendor_id))
                    : flutter::EncodableValue();
            map[flutter::EncodableValue("deviceId")] =
                info.device_id.has_value()
                    ? flutter::EncodableValue(
                          static_cast<int32_t>(*info.device_id))
                    : flutter::EncodableValue();
            map[flutter::EncodableValue("revision")] =
                info.revision.has_value()
                    ? flutter::EncodableValue(
                          static_cast<int32_t>(*info.revision))
                    : flutter::EncodableValue();
            result->Success(flutter::EncodableValue(map));
          }
        } else {
          result->NotImplemented();
        }
      });
  SetChildContent(flutter_controller_->view()->GetNativeWindow());

  if (show_on_first_frame_) {
    flutter_controller_->engine()->SetNextFrameCallback([&]() {
      this->Show();
    });

    // Flutter can complete the first frame before the "show window" callback
    // is registered. The following call ensures a frame is pending to ensure
    // the window is shown. It is a no-op if the first frame hasn't completed
    // yet.
    flutter_controller_->ForceRedraw();
  }

  return true;
}

void FlutterWindow::HandleAssistantCall(
    const flutter::MethodCall<flutter::EncodableValue>& call,
    std::unique_ptr<flutter::MethodResult<flutter::EncodableValue>> result) {
  const std::string& method = call.method_name();
  const std::vector<double> args = AssistantDoubleArgs(call.arguments());
  HWND hwnd = GetHandle();

  if (method == "display_info") {
    // Ten doubles per monitor: frame and work area in logical pixels with a
    // top-left origin, then the DPI scale and a primary flag.
    flutter::EncodableList flat;
    for (const auto& monitor : EnumerateAssistantMonitors()) {
      const double s = monitor.scale;
      flat.push_back(monitor.frame.left / s);
      flat.push_back(monitor.frame.top / s);
      flat.push_back((monitor.frame.right - monitor.frame.left) / s);
      flat.push_back((monitor.frame.bottom - monitor.frame.top) / s);
      flat.push_back(monitor.work.left / s);
      flat.push_back(monitor.work.top / s);
      flat.push_back((monitor.work.right - monitor.work.left) / s);
      flat.push_back((monitor.work.bottom - monitor.work.top) / s);
      flat.push_back(s);
      flat.push_back(monitor.primary ? 1.0 : 0.0);
    }
    result->Success(flat);
    return;
  }

  if (method == "set_rect") {
    if (args.size() >= 4 && hwnd) {
      // Find the monitor whose logical frame contains the target origin so
      // mixed-DPI setups convert with the right scale.
      double scale = MonitorScaleForWindow(hwnd);
      for (const auto& monitor : EnumerateAssistantMonitors()) {
        const double s = monitor.scale;
        if (args[0] >= monitor.frame.left / s &&
            args[0] < monitor.frame.right / s &&
            args[1] >= monitor.frame.top / s &&
            args[1] < monitor.frame.bottom / s) {
          scale = s;
          break;
        }
      }
      SetWindowPos(hwnd, nullptr, static_cast<int>(std::lround(args[0] * scale)),
                   static_cast<int>(std::lround(args[1] * scale)),
                   static_cast<int>(std::lround(args[2] * scale)),
                   static_cast<int>(std::lround(args[3] * scale)),
                   SWP_NOACTIVATE | SWP_NOZORDER);
    }
    result->Success();
    return;
  }

  if (method == "set_input") {
    if (hwnd) {
      const double scale = MonitorScaleForWindow(hwnd);
      LONG_PTR style = GetWindowLongPtr(hwnd, GWL_EXSTYLE);
      if (args.size() < 4) {
        // Nothing is interactive: the whole panel clicks through.
        SetWindowRgn(hwnd, nullptr, TRUE);
        SetWindowLongPtr(hwnd, GWL_EXSTYLE, style | WS_EX_TRANSPARENT);
      } else {
        SetWindowLongPtr(hwnd, GWL_EXSTYLE, style & ~WS_EX_TRANSPARENT);
        HRGN region = CreateRectRgn(0, 0, 0, 0);
        for (size_t i = 0; i + 3 < args.size(); i += 4) {
          HRGN rect = CreateRectRgn(
              static_cast<int>(std::lround(args[i] * scale)),
              static_cast<int>(std::lround(args[i + 1] * scale)),
              static_cast<int>(std::lround((args[i] + args[i + 2]) * scale)),
              static_cast<int>(std::lround((args[i + 1] + args[i + 3]) * scale)));
          CombineRgn(region, region, rect, RGN_OR);
          DeleteObject(rect);
        }
        // The system owns the region after a successful call.
        if (!SetWindowRgn(hwnd, region, TRUE)) {
          DeleteObject(region);
        }
      }
    }
    result->Success();
    return;
  }

  if (method == "show_window") {
    if (hwnd) {
      ShowWindow(hwnd, SW_SHOWNOACTIVATE);
    }
    result->Success();
    return;
  }

  if (method == "detach") {
    if (hwnd) {
      ShowWindow(hwnd, SW_HIDE);
    }
    result->Success();
    return;
  }

  result->NotImplemented();
}

void FlutterWindow::SendAssistantEvent(const std::string& event) {
  if (assistant_window_channel_) {
    assistant_window_channel_->InvokeMethod(event, nullptr);
  }
}

void FlutterWindow::OnDestroy() {
  gpu_info_channel_ = nullptr;
  assistant_window_channel_ = nullptr;
  if (flutter_controller_) {
    std::shared_ptr<std::atomic<bool>> destroy_done;
    if (!assistant_mode_) {
      // Guard against a stuck Raster/FXC thread hanging engine teardown and
      // leaving a zombie process playing audio after the main window closes.
      destroy_done = std::make_shared<std::atomic<bool>>(false);
      std::thread([destroy_done]() {
        std::this_thread::sleep_for(std::chrono::seconds(3));
        if (!destroy_done->load(std::memory_order_acquire)) {
          TerminateProcess(GetCurrentProcess(), 0);
        }
      }).detach();
    }

    flutter_controller_ = nullptr;
    if (destroy_done) {
      destroy_done->store(true, std::memory_order_release);
    }
  }

  Win32Window::OnDestroy();
}

LRESULT
FlutterWindow::MessageHandler(HWND hwnd, UINT const message,
                              WPARAM const wparam,
                              LPARAM const lparam) noexcept {
  // Give Flutter, including plugins, an opportunity to handle window messages.
  if (flutter_controller_) {
    std::optional<LRESULT> result =
        flutter_controller_->HandleTopLevelWindowProc(hwnd, message, wparam,
                                                      lparam);
    if (result) {
      return *result;
    }
  }

  if (assistant_mode_) {
    switch (message) {
      case WM_ERASEBKGND:
        // Flutter paints every pixel; erasing would flash opaque black.
        return 1;
      case WM_CLOSE:
        // Dart decides whether the panel goes away; never destroy here.
        SendAssistantEvent("window_close_requested");
        return 0;
      case WM_ACTIVATE:
        if (LOWORD(wparam) == WA_INACTIVE) {
          SendAssistantEvent("window_blurred");
        }
        break;
      case WM_DISPLAYCHANGE:
        SendAssistantEvent("displays_changed");
        break;
      case WM_DPICHANGED:
        SendAssistantEvent("scale_changed");
        break;
    }
  }

  switch (message) {
    case WM_FONTCHANGE:
      if (flutter_controller_ && flutter_controller_->engine()) {
        flutter_controller_->engine()->ReloadSystemFonts();
      }
      break;
  }

  return Win32Window::MessageHandler(hwnd, message, wparam, lparam);
}
