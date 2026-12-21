#ifndef RUNE_GL_TEXTURE_WINDOWS_RUNE_GL_TEXTURE_WINDOWS_H_
#define RUNE_GL_TEXTURE_WINDOWS_RUNE_GL_TEXTURE_WINDOWS_H_

#ifndef NOMINMAX
#define NOMINMAX
#endif
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#include <d3d11.h>
#include <dxgi.h>
#include <flutter_texture_registrar.h>
#include <windows.h>

#include <atomic>
#include <condition_variable>
#include <cstdint>
#include <memory>
#include <mutex>
#include <string>
#include <thread>
#include <vector>

#include "angle_loader.h"

namespace rune_gl {

struct CreateOptions {
  uint32_t width = 2;
  uint32_t height = 2;
  std::string shader_dir;
  std::string asset_dir;
  std::string cache_dir;
  std::string scene_id;
};

struct CreateError {
  std::string code;
  std::string message;
};

struct WarmupProgress {
  uint32_t completed_steps = 0;
  uint32_t total_steps = 0;
  float progress = 0.0f;
  float eta_seconds = -1.0f;
  int32_t current_scene_id = -1;
  uint8_t is_complete = 0;
};

// Dedicated ANGLE (Vulkan with D3D11 fallback) + DXGI shared handle texture
// producer for Windows.
//
// Owns an independent D3D11 device, independent ANGLE EGLDisplay/EGLContext,
// double-buffered DXGI shared textures, and a dedicated background render
// thread so Flutter's internal ANGLE context is never touched.
class RuneGlTextureWindows
    : public std::enable_shared_from_this<RuneGlTextureWindows> {
 public:
  static std::shared_ptr<RuneGlTextureWindows> Create(
      FlutterDesktopTextureRegistrarRef registrar,
      const CreateOptions& options,
      CreateError* error_out);

  ~RuneGlTextureWindows();

  RuneGlTextureWindows(const RuneGlTextureWindows&) = delete;
  RuneGlTextureWindows& operator=(const RuneGlTextureWindows&) = delete;

  int64_t texture_id() const { return texture_id_; }

  void Resize(uint32_t width, uint32_t height);
  bool SetScene(const std::string& scene_id, std::string* error_out);
  void RequestFrame();
  bool StartWarmup(uint32_t tier,
                   WarmupProgress* out_progress,
                   bool* out_active,
                   std::string* error_out);
  bool GetWarmupProgress(WarmupProgress* out_progress, bool* out_active);
  void Dispose();

 private:
  struct SurfaceSlot {
    ID3D11Texture2D* d3d_texture = nullptr;
    HANDLE shared_handle = nullptr;
    EGLSurface egl_surface = kEglNoSurface;
    uint32_t width = 0;
    uint32_t height = 0;
    uint32_t flutter_refs = 0;
    bool retired = false;
  };

  struct DescriptorLease {
    std::shared_ptr<RuneGlTextureWindows> owner;
    std::shared_ptr<SurfaceSlot> slot;
    ID3D11Texture2D* d3d_texture_ref = nullptr;
    ID3D11Device* d3d_device_ref = nullptr;
    FlutterDesktopGpuSurfaceDescriptor descriptor{};
  };

  using GetProcAddrFn = const void* (*)(const char*);
  using RuneGlCreateFn = void* (*)(const char*, const char*, const char*);
  using RuneGlDestroyFn = void (*)(void*, GetProcAddrFn);
  using RuneGlSetSceneFn = int32_t (*)(void*, const char*);
  using RuneGlRenderToSurfaceFn =
      int32_t (*)(void*, uint32_t, uint32_t, uint32_t, GetProcAddrFn);
  using RuneGlWarmupBeginFn = int32_t (*)(void*, uint32_t, WarmupProgress*);
  using RuneGlWarmupStepFn = int32_t (*)(void*, GetProcAddrFn, WarmupProgress*);
  using RuneGlWarmupGetProgressFn = int32_t (*)(const void*, WarmupProgress*);

  struct HubSymbols {
    HMODULE module = nullptr;
    bool owns_module = false;
    RuneGlCreateFn create = nullptr;
    RuneGlDestroyFn destroy = nullptr;
    RuneGlSetSceneFn set_scene = nullptr;
    RuneGlRenderToSurfaceFn render_to_surface = nullptr;
    RuneGlWarmupBeginFn warmup_begin = nullptr;
    RuneGlWarmupStepFn warmup_step = nullptr;
    RuneGlWarmupGetProgressFn warmup_get_progress = nullptr;
  };

  explicit RuneGlTextureWindows(FlutterDesktopTextureRegistrarRef registrar,
                                CreateOptions options);

  bool StartAndWaitForInit(CreateError* error_out);
  bool RegisterWithFlutter(CreateError* error_out);

  void RenderThreadMain();
  bool InitializeOnRenderThread(CreateError* error_out);
  void ShutdownOnRenderThread();

  bool LoadHubSymbols(CreateError* error_out);
  void UnloadHubSymbols();

  bool ChooseEs3ConfigAndContext(EGLDisplay display,
                                 EGLConfig* out_config,
                                 EGLContext* out_context,
                                 int* out_gles_minor,
                                 std::string* error_out);
  bool ProbeD3d11SharedHandleInterop(EGLDisplay display,
                                     EGLConfig config,
                                     EGLContext context,
                                     std::string* error_out);
  bool TryInitializeVulkanBackend(int* out_gles_minor, std::string* reason_out);
  bool InitializeD3d11Backend(int* out_gles_minor, CreateError* error_out);

  bool CreateDoubleBufferedSlots(uint32_t width,
                                 uint32_t height,
                                 std::shared_ptr<SurfaceSlot> out_slots[2],
                                 std::string* error_out);
  void DestroySlotEglSurface(SurfaceSlot* slot);
  void ReapRetiredSlotsLocked();

  static const void* ResolveCurrentThreadGlProc(const char* name);

  static const FlutterDesktopGpuSurfaceDescriptor* ObtainSurfaceDescriptor(
      size_t width,
      size_t height,
      void* user_data);
  static void ReleaseSurfaceDescriptor(void* release_context);
  static void OnTextureUnregistered(void* user_data);

  FlutterDesktopTextureRegistrarRef registrar_ = nullptr;
  CreateOptions options_;
  int64_t texture_id_ = -1;
  void* registration_user_data_ = nullptr;

  // Render-thread owned ANGLE/D3D11/Rust objects.
  AngleLoader angle_;
  HubSymbols hub_;
  ID3D11Device* d3d_device_ = nullptr;
  ID3D11DeviceContext* d3d_context_ = nullptr;
  EGLDeviceEXT egl_device_ = kEglNoDeviceExt;
  EGLDisplay egl_display_ = kEglNoDisplay;
  bool owns_egl_display_ = false;
  EGLConfig egl_config_ = nullptr;
  EGLContext egl_context_ = kEglNoContext;
  std::string angle_backend_name_;
  int gles_minor_version_ = 0;
  void* rust_renderer_ = nullptr;

  std::thread render_thread_;
  std::mutex mutex_;
  std::condition_variable cv_;

  // Initialization handshake.
  bool init_done_ = false;
  bool init_ok_ = false;
  CreateError init_error_;

  // Shared state protected by `mutex_`.
  bool stopping_ = false;
  bool disposed_ = false;
  bool frame_requested_ = false;
  bool has_reapable_retired_ = false;
  uint32_t desired_width_ = 2;
  uint32_t desired_height_ = 2;
  uint32_t active_width_ = 0;
  uint32_t active_height_ = 0;
  uint32_t failed_resize_width_ = 0;
  uint32_t failed_resize_height_ = 0;
  uint64_t resize_error_log_count_ = 0;
  std::string pending_scene_id_;
  bool has_pending_scene_ = false;
  bool warmup_begin_pending_ = false;
  uint32_t pending_warmup_tier_ = 2;
  bool warmup_active_ = false;
  bool warmup_has_progress_ = false;
  WarmupProgress warmup_progress_{};

  std::shared_ptr<SurfaceSlot> slots_[2];
  std::vector<std::shared_ptr<SurfaceSlot>> retired_slots_;
  int front_index_ = 0;
  bool has_rendered_frame_ = false;
};

}  // namespace rune_gl

#endif  // RUNE_GL_TEXTURE_WINDOWS_RUNE_GL_TEXTURE_WINDOWS_H_
