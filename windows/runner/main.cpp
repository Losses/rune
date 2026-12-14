#include <flutter/dart_project.h>
#include <flutter/flutter_view_controller.h>
#include <windows.h>
#include <shellapi.h>

#include <algorithm>
#include <cerrno>
#include <cstdint>
#include <cstdlib>
#include <string>
#include <vector>

#include "dxbc_cache.h"
#include "flutter_window.h"
#include "utils.h"

namespace {

DWORD ParseParentPidArgument(const std::vector<std::string>& args) {
  constexpr const char* kPrefix = "--parent-pid=";
  constexpr size_t kPrefixLen = 13;
  for (const auto& arg : args) {
    if (arg.rfind(kPrefix, 0) == 0 && arg.size() > kPrefixLen) {
      const char* value = arg.c_str() + kPrefixLen;
      errno = 0;
      char* end = nullptr;
      unsigned long parsed = std::strtoul(value, &end, 10);
      if (errno == 0 && end != value && *end == '\0' && parsed > 0 &&
          parsed <= MAXDWORD) {
        return static_cast<DWORD>(parsed);
      }
    }
  }
  return 0;
}

bool HasWarmupAssetsArgument(const std::vector<std::string>& args) {
  constexpr const char* kPrefix = "--warmup-assets=";
  constexpr size_t kPrefixLen = 16;
  for (size_t i = 0; i < args.size(); ++i) {
    const auto& arg = args[i];
    if (arg == "--warmup-assets" && i + 1 < args.size() &&
        !args[i + 1].empty()) {
      return true;
    }
    if (arg.rfind(kPrefix, 0) == 0 && arg.size() > kPrefixLen) {
      return true;
    }
  }
  return false;
}

DWORD WINAPI ParentProcessWatcherThread(LPVOID param) {
  const DWORD parent_pid =
      static_cast<DWORD>(reinterpret_cast<uintptr_t>(param));
  HANDLE parent_handle = ::OpenProcess(SYNCHRONIZE, FALSE, parent_pid);
  if (parent_handle == nullptr) {
    ::TerminateProcess(::GetCurrentProcess(), 0);
    return 0;
  }
  ::WaitForSingleObject(parent_handle, INFINITE);
  ::CloseHandle(parent_handle);
  ::TerminateProcess(::GetCurrentProcess(), 0);
  return 0;
}

void StartParentProcessWatcher(DWORD parent_pid) {
  if (parent_pid == 0) {
    return;
  }
  HANDLE thread = ::CreateThread(
      nullptr, 0, ParentProcessWatcherThread,
      reinterpret_cast<LPVOID>(static_cast<uintptr_t>(parent_pid)), 0, nullptr);
  if (thread != nullptr) {
    ::CloseHandle(thread);
  }
}

}  // namespace

#include <bitsdojo_window_windows/bitsdojo_window_plugin.h>
// The assistant child keeps the stock frame: configuring bitsdojo here would
// subclass a window this process never creates.
static const bool assistant_launch =
    wcsstr(GetCommandLineW(), L"--assistant-window") != nullptr;
auto bdw = assistant_launch
               ? 0
               : bitsdojo_window_configure(BDW_CUSTOM_FRAME | BDW_HIDE_ON_STARTUP);

int APIENTRY wWinMain(_In_ HINSTANCE instance, _In_opt_ HINSTANCE prev,
                      _In_ wchar_t *command_line, _In_ int show_command) {
  std::vector<std::string> command_line_arguments =
      GetCommandLineArguments();
  const bool warmup_shaders =
      std::find(command_line_arguments.begin(), command_line_arguments.end(),
                "--warmup-shaders") != command_line_arguments.end();
  const bool warmup_worker =
      warmup_shaders && HasWarmupAssetsArgument(command_line_arguments);

  if (warmup_shaders) {
    ::SetPriorityClass(::GetCurrentProcess(), BELOW_NORMAL_PRIORITY_CLASS);
  }

  // The silent shader warmup and the assistant child run beside a normal
  // instance, so each takes its own mutex. Targeted warmup workers
  // (--warmup-assets=...) skip the single-instance mutex so the parent
  // coordinator can run multiple concurrent workers.
  HANDLE hMutex = nullptr;
  if (!warmup_worker) {
    hMutex = CreateMutex(NULL, TRUE,
                         assistant_launch ? L"Rune_Assistant_Mutex"
                         : warmup_shaders ? L"Rune_ShaderWarmup_Mutex"
                                          : L"Rune_SingleInstance_Mutex");
    DWORD dwError = GetLastError();

    // If the mutex already exists, it means another instance is running
    if (dwError == ERROR_ALREADY_EXISTS) {
      if (!warmup_shaders && !assistant_launch) {
        // Find the existing window
        HWND hwnd = ::FindWindow(L"FLUTTER_RUNNER_WIN32_WINDOW", L"Rune");
        if (hwnd != NULL) {
          // If the window is minimized, restore it
          if (::IsIconic(hwnd)) {
            ::ShowWindow(hwnd, SW_RESTORE);
          }
          // Bring the window to the foreground
          ::SetForegroundWindow(hwnd);
        }
      }
      // Release the mutex handle
      ReleaseMutex(hMutex);
      CloseHandle(hMutex);
      return (warmup_shaders || assistant_launch) ? EXIT_SUCCESS : EXIT_FAILURE;
    }
  }

  if (warmup_shaders) {
    StartParentProcessWatcher(ParseParentPidArgument(command_line_arguments));
  }

  // Attach to console when present (e.g., 'flutter run') or create a
  // new console when running with a debugger.
  if (!::AttachConsole(ATTACH_PARENT_PROCESS) && ::IsDebuggerPresent()) {
    CreateAndAttachConsole();
  }

  // Initialize COM, so that it is available for use in the library and/or
  // plugins.
  ::CoInitializeEx(nullptr, COINIT_APARTMENTTHREADED);

  InstallDxbcDiskCache();

  flutter::DartProject project(L"data");

  project.set_dart_entrypoint_arguments(std::move(command_line_arguments));

  // The warmup needs the engine's GPU context but never a visible window:
  // the window stays unshown, so nothing flashes on screen or in the taskbar.
  // The assistant child shows its panel only when Dart asks it to.
  FlutterWindow window(project,
                       /*show_on_first_frame=*/!warmup_shaders && !assistant_launch,
                       /*assistant_mode=*/assistant_launch);
  Win32Window::Point origin(10, 10);
  Win32Window::Size size =
      assistant_launch ? Win32Window::Size(340, 360) : Win32Window::Size(1280, 720);
  // A distinct title keeps FindWindow (single-instance activation) from
  // matching the warmup's hidden window or the assistant's panel.
  const wchar_t* title = assistant_launch ? L"Rune Assistant"
                         : warmup_shaders ? L"Rune Shader Warmup"
                                          : L"Rune";
  if (!window.Create(title, origin, size)) {
    return EXIT_FAILURE;
  }
  window.SetQuitOnClose(true);

  ::MSG msg;
  while (::GetMessage(&msg, nullptr, 0, 0)) {
    ::TranslateMessage(&msg);
    ::DispatchMessage(&msg);
  }

  ::CoUninitialize();

  if (hMutex != nullptr) {
    ReleaseMutex(hMutex);
    CloseHandle(hMutex);
  }
  return EXIT_SUCCESS;
}
