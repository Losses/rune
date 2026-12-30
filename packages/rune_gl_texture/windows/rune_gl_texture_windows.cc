#include "rune_gl_texture_windows.h"

#include <algorithm>
#include <cctype>
#include <cstdio>
#include <utility>

namespace rune_gl {

namespace {

constexpr uint32_t kSurfaceFlagNone = 0u;

thread_local const AngleLoader* g_tls_angle_loader = nullptr;

enum class AngleBackendPreference {
  kAuto,
  kVulkan,
  kD3d11,
};

void LogAngleInfo(const std::string& msg) {
  std::fprintf(stderr, "[rune_gl_texture] %s\n", msg.c_str());
  std::fflush(stderr);
  std::string line = "[rune_gl_texture] " + msg + "\n";
  OutputDebugStringA(line.c_str());
}

AngleBackendPreference ReadAngleBackendPreference(std::string* mode_name_out) {
  char buf[64] = {};
  const DWORD len = GetEnvironmentVariableA(
      "RUNE_ANGLE_BACKEND", buf, static_cast<DWORD>(sizeof(buf)));
  if (len == 0 || len >= sizeof(buf)) {
    if (mode_name_out != nullptr) {
      *mode_name_out = "auto";
    }
    return AngleBackendPreference::kAuto;
  }

  std::string raw(buf, len);
  size_t start = 0;
  while (start < raw.size() &&
         std::isspace(static_cast<unsigned char>(raw[start]))) {
    ++start;
  }
  size_t end = raw.size();
  while (end > start &&
         std::isspace(static_cast<unsigned char>(raw[end - 1]))) {
    --end;
  }
  std::string trimmed = raw.substr(start, end - start);
  for (char& ch : trimmed) {
    ch = static_cast<char>(std::tolower(static_cast<unsigned char>(ch)));
  }

  if (trimmed.empty() || trimmed == "auto") {
    if (mode_name_out != nullptr) {
      *mode_name_out = "auto";
    }
    return AngleBackendPreference::kAuto;
  }
  if (trimmed == "vulkan") {
    if (mode_name_out != nullptr) {
      *mode_name_out = "vulkan";
    }
    return AngleBackendPreference::kVulkan;
  }
  if (trimmed == "d3d11") {
    if (mode_name_out != nullptr) {
      *mode_name_out = "d3d11";
    }
    return AngleBackendPreference::kD3d11;
  }

  LogAngleInfo("Unknown RUNE_ANGLE_BACKEND='" + trimmed +
               "', defaulting to auto");
  if (mode_name_out != nullptr) {
    *mode_name_out = "auto";
  }
  return AngleBackendPreference::kAuto;
}

std::string SafeGlString(const AngleLoader& angle, unsigned int token) {
  if (angle.glGetString == nullptr) {
    return "<unavailable>";
  }
  const unsigned char* s = angle.glGetString(token);
  if (s == nullptr) {
    return "<null>";
  }
  return reinterpret_cast<const char*>(s);
}

uint32_t ClampDimension(uint32_t value) {
  if (value < 2u) {
    return 2u;
  }
  if (value > 8192u) {
    return 8192u;
  }
  return value & ~1u;
}

std::string FormatEglError(const char* prefix, EGLint err) {
  char buf[160] = {};
  std::snprintf(buf, sizeof(buf), "%s (EGL error 0x%04X)", prefix,
                static_cast<unsigned int>(err));
  return std::string(buf);
}

std::string FormatHresultError(const char* prefix, HRESULT hr) {
  char buf[160] = {};
  std::snprintf(buf, sizeof(buf), "%s (HRESULT 0x%08X)", prefix,
                static_cast<unsigned int>(hr));
  return std::string(buf);
}

template <typename T>
void SafeRelease(T** ptr) {
  if (*ptr != nullptr) {
    (*ptr)->Release();
    *ptr = nullptr;
  }
}

template <typename Fn>
bool LoadHubProc(HMODULE mod, const char* name, Fn* out) {
  FARPROC proc = GetProcAddress(mod, name);
  if (proc == nullptr) {
    return false;
  }
  *out = reinterpret_cast<Fn>(proc);
  return true;
}

}  // namespace

RuneGlTextureWindows::RuneGlTextureWindows(
    FlutterDesktopTextureRegistrarRef registrar,
    CreateOptions options)
    : registrar_(registrar),
      options_(std::move(options)),
      desired_width_(ClampDimension(options_.width)),
      desired_height_(ClampDimension(options_.height)) {}

RuneGlTextureWindows::~RuneGlTextureWindows() {
  if (render_thread_.joinable()) {
    {
      std::lock_guard<std::mutex> lock(mutex_);
      stopping_ = true;
    }
    cv_.notify_all();
    render_thread_.join();
  }
}

std::shared_ptr<RuneGlTextureWindows> RuneGlTextureWindows::Create(
    FlutterDesktopTextureRegistrarRef registrar,
    const CreateOptions& options,
    CreateError* error_out) {
  if (registrar == nullptr) {
    if (error_out != nullptr) {
      error_out->code = "INVALID_REGISTRAR";
      error_out->message = "Flutter texture registrar is null";
    }
    return nullptr;
  }

  auto instance = std::shared_ptr<RuneGlTextureWindows>(
      new RuneGlTextureWindows(registrar, options));

  if (!instance->StartAndWaitForInit(error_out)) {
    return nullptr;
  }

  if (!instance->RegisterWithFlutter(error_out)) {
    instance->Dispose();
    return nullptr;
  }

  // Trigger an initial frame immediately so the first surface is ready.
  instance->RequestFrame();
  return instance;
}

bool RuneGlTextureWindows::StartAndWaitForInit(CreateError* error_out) {
  render_thread_ = std::thread(&RuneGlTextureWindows::RenderThreadMain, this);

  std::unique_lock<std::mutex> lock(mutex_);
  cv_.wait(lock, [this]() { return init_done_; });
  const bool ok = init_ok_;
  const CreateError err = init_error_;
  lock.unlock();

  if (!ok) {
    if (render_thread_.joinable()) {
      render_thread_.join();
    }
    if (error_out != nullptr) {
      *error_out = err;
    }
    return false;
  }
  return true;
}

bool RuneGlTextureWindows::RegisterWithFlutter(CreateError* error_out) {
  auto* holder = new std::shared_ptr<RuneGlTextureWindows>(shared_from_this());

  FlutterDesktopTextureInfo info{};
  info.type = kFlutterDesktopGpuSurfaceTexture;
  info.gpu_surface_config.struct_size =
      sizeof(FlutterDesktopGpuSurfaceTextureConfig);
  info.gpu_surface_config.type = kFlutterDesktopGpuSurfaceTypeDxgiSharedHandle;
  info.gpu_surface_config.callback =
      &RuneGlTextureWindows::ObtainSurfaceDescriptor;
  info.gpu_surface_config.user_data = holder;

  const int64_t id =
      FlutterDesktopTextureRegistrarRegisterExternalTexture(registrar_, &info);
  if (id < 0) {
    delete holder;
    if (error_out != nullptr) {
      error_out->code = "REGISTER_FAILED";
      error_out->message =
          "FlutterDesktopTextureRegistrarRegisterExternalTexture failed";
    }
    return false;
  }

  std::lock_guard<std::mutex> lock(mutex_);
  texture_id_ = id;
  registration_user_data_ = holder;
  return true;
}

void RuneGlTextureWindows::Resize(uint32_t width, uint32_t height) {
  const uint32_t clamped_w = ClampDimension(width);
  const uint32_t clamped_h = ClampDimension(height);
  {
    std::lock_guard<std::mutex> lock(mutex_);
    if (stopping_ || disposed_) {
      return;
    }
    desired_width_ = clamped_w;
    desired_height_ = clamped_h;
    if (clamped_w != failed_resize_width_ ||
        clamped_h != failed_resize_height_) {
      failed_resize_width_ = 0;
      failed_resize_height_ = 0;
    }
    frame_requested_ = true;
  }
  cv_.notify_one();
}

bool RuneGlTextureWindows::SetScene(const std::string& scene_id,
                                    std::string* error_out) {
  if (scene_id.empty()) {
    if (error_out != nullptr) {
      *error_out = "sceneId must be non-empty";
    }
    return false;
  }
  {
    std::lock_guard<std::mutex> lock(mutex_);
    if (stopping_ || disposed_) {
      if (error_out != nullptr) {
        *error_out = "RuneGlTextureWindows is disposed";
      }
      return false;
    }
    pending_scene_id_ = scene_id;
    has_pending_scene_ = true;
    frame_requested_ = true;
  }
  cv_.notify_one();
  return true;
}

void RuneGlTextureWindows::RequestFrame() {
  {
    std::lock_guard<std::mutex> lock(mutex_);
    if (stopping_ || disposed_) {
      return;
    }
    frame_requested_ = true;
  }
  cv_.notify_one();
}

bool RuneGlTextureWindows::StartWarmup(uint32_t tier,
                                       WarmupProgress* out_progress,
                                       bool* out_active,
                                       std::string* error_out) {
  if (tier > 3u) {
    if (error_out != nullptr) {
      *error_out = "Invalid warmup tier (expected 0..=3)";
    }
    return false;
  }

  WarmupProgress snapshot{};
  bool active = false;
  {
    std::lock_guard<std::mutex> lock(mutex_);
    if (stopping_ || disposed_) {
      if (error_out != nullptr) {
        *error_out = "RuneGlTextureWindows is disposed";
      }
      return false;
    }
    if (hub_.warmup_begin == nullptr || hub_.warmup_step == nullptr) {
      warmup_active_ = false;
      warmup_begin_pending_ = false;
      warmup_has_progress_ = true;
      warmup_progress_ = WarmupProgress{0, 0, 1.0f, 0.0f, -1, 1};
      snapshot = warmup_progress_;
      active = false;
    } else {
      pending_warmup_tier_ = tier;
      warmup_begin_pending_ = true;
      warmup_active_ = true;
      warmup_has_progress_ = true;
      warmup_progress_ =
          WarmupProgress{0, tier == 0 ? 9u : 11u, 0.0f, -1.0f, -1, 0};
      frame_requested_ = true;
      snapshot = warmup_progress_;
      active = true;
    }
  }
  if (active) {
    cv_.notify_one();
  }
  if (out_progress != nullptr) {
    *out_progress = snapshot;
  }
  if (out_active != nullptr) {
    *out_active = active;
  }
  return true;
}

bool RuneGlTextureWindows::GetWarmupProgress(WarmupProgress* out_progress,
                                             bool* out_active) {
  std::lock_guard<std::mutex> lock(mutex_);
  if (!warmup_has_progress_) {
    return false;
  }
  if (out_progress != nullptr) {
    *out_progress = warmup_progress_;
  }
  if (out_active != nullptr) {
    *out_active = warmup_active_;
  }
  return true;
}

void RuneGlTextureWindows::Dispose() {
  int64_t id_to_unregister = -1;
  void* user_data_to_free = nullptr;

  {
    std::lock_guard<std::mutex> lock(mutex_);
    if (disposed_) {
      return;
    }
    disposed_ = true;
    stopping_ = true;
    id_to_unregister = texture_id_;
    texture_id_ = -1;
    user_data_to_free = registration_user_data_;
    registration_user_data_ = nullptr;
  }
  cv_.notify_all();

  if (render_thread_.joinable()) {
    render_thread_.join();
  }

  if (id_to_unregister >= 0 && registrar_ != nullptr) {
    FlutterDesktopTextureRegistrarUnregisterExternalTexture(
        registrar_, id_to_unregister,
        &RuneGlTextureWindows::OnTextureUnregistered, user_data_to_free);
  } else if (user_data_to_free != nullptr) {
    OnTextureUnregistered(user_data_to_free);
  }
}

const void* RuneGlTextureWindows::ResolveCurrentThreadGlProc(const char* name) {
  if (g_tls_angle_loader == nullptr) {
    return nullptr;
  }
  return g_tls_angle_loader->ResolveGlProc(name);
}

bool RuneGlTextureWindows::LoadHubSymbols(CreateError* error_out) {
  HMODULE mod = GetModuleHandleW(L"hub.dll");
  bool owns = false;
  if (mod == nullptr) {
    mod = LoadLibraryW(L"hub.dll");
    owns = (mod != nullptr);
  }
  if (mod == nullptr) {
    if (error_out != nullptr) {
      error_out->code = "HUB_LOAD_FAILED";
      error_out->message = "Could not load hub.dll for visualizer-gl FFI";
    }
    return false;
  }

  HubSymbols syms{};
  syms.module = mod;
  syms.owns_module = owns;
  const bool ok =
      LoadHubProc(mod, "rune_gl_create", &syms.create) &&
      LoadHubProc(mod, "rune_gl_destroy", &syms.destroy) &&
      LoadHubProc(mod, "rune_gl_set_scene", &syms.set_scene) &&
      LoadHubProc(mod, "rune_gl_render_to_surface", &syms.render_to_surface);

  if (!ok) {
    if (owns) {
      FreeLibrary(mod);
    }
    if (error_out != nullptr) {
      error_out->code = "HUB_LOAD_FAILED";
      error_out->message =
          "Required rune_gl_* FFI exports are missing from hub.dll";
    }
    return false;
  }

  LoadHubProc(mod, "rune_gl_warmup_begin", &syms.warmup_begin);
  LoadHubProc(mod, "rune_gl_warmup_step", &syms.warmup_step);
  LoadHubProc(mod, "rune_gl_warmup_get_progress", &syms.warmup_get_progress);

  hub_ = syms;
  return true;
}

void RuneGlTextureWindows::UnloadHubSymbols() {
  if (hub_.owns_module && hub_.module != nullptr) {
    FreeLibrary(hub_.module);
  }
  hub_ = HubSymbols{};
}

void RuneGlTextureWindows::DestroySlotEglSurface(SurfaceSlot* slot) {
  if (slot == nullptr) {
    return;
  }
  if (slot->egl_surface != kEglNoSurface && egl_display_ != kEglNoDisplay &&
      angle_.eglDestroySurface != nullptr) {
    angle_.eglDestroySurface(egl_display_, slot->egl_surface);
    slot->egl_surface = kEglNoSurface;
  }
}

void RuneGlTextureWindows::ReapRetiredSlotsLocked() {
  auto it = retired_slots_.begin();
  while (it != retired_slots_.end()) {
    if ((*it)->flutter_refs == 0) {
      DestroySlotEglSurface(it->get());
      it = retired_slots_.erase(it);
    } else {
      ++it;
    }
  }
}

bool RuneGlTextureWindows::CreateDoubleBufferedSlots(
    uint32_t width,
    uint32_t height,
    std::shared_ptr<SurfaceSlot> out_slots[2],
    std::string* error_out) {
  std::shared_ptr<SurfaceSlot> created[2];

  for (int i = 0; i < 2; ++i) {
    D3D11_TEXTURE2D_DESC desc{};
    desc.Width = width;
    desc.Height = height;
    desc.MipLevels = 1;
    desc.ArraySize = 1;
    desc.Format = DXGI_FORMAT_B8G8R8A8_UNORM;
    desc.SampleDesc.Count = 1;
    desc.SampleDesc.Quality = 0;
    desc.Usage = D3D11_USAGE_DEFAULT;
    desc.BindFlags = D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE;
    desc.CPUAccessFlags = 0;
    desc.MiscFlags = D3D11_RESOURCE_MISC_SHARED;

    ID3D11Texture2D* tex = nullptr;
    HRESULT hr = d3d_device_->CreateTexture2D(&desc, nullptr, &tex);
    if (FAILED(hr) || tex == nullptr) {
      if (error_out != nullptr) {
        *error_out = FormatHresultError("CreateTexture2D failed", hr);
      }
      for (int j = 0; j < i; ++j) {
        DestroySlotEglSurface(created[j].get());
      }
      return false;
    }

    IDXGIResource* dxgi_resource = nullptr;
    hr = tex->QueryInterface(__uuidof(IDXGIResource),
                             reinterpret_cast<void**>(&dxgi_resource));
    if (FAILED(hr) || dxgi_resource == nullptr) {
      tex->Release();
      if (error_out != nullptr) {
        *error_out =
            FormatHresultError("QueryInterface(IDXGIResource) failed", hr);
      }
      for (int j = 0; j < i; ++j) {
        DestroySlotEglSurface(created[j].get());
      }
      return false;
    }

    HANDLE shared_handle = nullptr;
    hr = dxgi_resource->GetSharedHandle(&shared_handle);
    dxgi_resource->Release();
    if (FAILED(hr) || shared_handle == nullptr) {
      tex->Release();
      if (error_out != nullptr) {
        *error_out =
            FormatHresultError("IDXGIResource::GetSharedHandle failed", hr);
      }
      for (int j = 0; j < i; ++j) {
        DestroySlotEglSurface(created[j].get());
      }
      return false;
    }

    const EGLint pbuffer_attribs[] = {
        kEglWidth,
        static_cast<EGLint>(width),
        kEglHeight,
        static_cast<EGLint>(height),
        kEglTextureFormat,
        kEglTextureRgba,
        kEglTextureTarget,
        kEglTexture2D,
        kEglNone,
    };

    EGLSurface surface = angle_.eglCreatePbufferFromClientBuffer(
        egl_display_, kEglD3DTexture2DShareHandleAngle,
        static_cast<EGLClientBuffer>(shared_handle), egl_config_,
        pbuffer_attribs);
    if (surface == kEglNoSurface) {
      tex->Release();
      if (error_out != nullptr) {
        *error_out = FormatEglError("eglCreatePbufferFromClientBuffer failed",
                                    angle_.eglGetError());
      }
      for (int j = 0; j < i; ++j) {
        DestroySlotEglSurface(created[j].get());
      }
      return false;
    }

    auto slot = std::shared_ptr<SurfaceSlot>(
        new SurfaceSlot(), [](SurfaceSlot* s) {
          if (s != nullptr) {
            SafeRelease(&s->d3d_texture);
            delete s;
          }
        });
    slot->d3d_texture = tex;
    slot->shared_handle = shared_handle;
    slot->egl_surface = surface;
    slot->width = width;
    slot->height = height;
    created[i] = std::move(slot);
  }

  out_slots[0] = std::move(created[0]);
  out_slots[1] = std::move(created[1]);
  return true;
}

bool RuneGlTextureWindows::ChooseEs3ConfigAndContext(EGLDisplay display,
                                                     EGLConfig* out_config,
                                                     EGLContext* out_context,
                                                     int* out_gles_minor,
                                                     std::string* error_out) {
  const EGLint config_attribs[] = {
      kEglSurfaceType,
      kEglPbufferBit,
      kEglBindToTextureRgba,
      static_cast<EGLint>(kEglTrue),
      kEglRenderableType,
      kEglOpenglEs3Bit,
      kEglRedSize,
      8,
      kEglGreenSize,
      8,
      kEglBlueSize,
      8,
      kEglAlphaSize,
      8,
      kEglNone,
  };
  EGLConfig config = nullptr;
  EGLint num_configs = 0;
  if (angle_.eglChooseConfig(display, config_attribs, &config, 1,
                             &num_configs) != kEglTrue ||
      num_configs < 1 || config == nullptr) {
    if (error_out != nullptr) {
      *error_out =
          FormatEglError("eglChooseConfig (ES3) failed", angle_.eglGetError());
    }
    return false;
  }

  // Prefer OpenGL ES 3.1; fall back to 3.0 if 3.1 is unavailable.
  int gles_minor = 1;
  const EGLint ctx_attribs_31[] = {
      kEglContextMajorVersion,
      3,
      kEglContextMinorVersion,
      1,
      kEglNone,
  };
  EGLContext context = angle_.eglCreateContext(display, config, kEglNoContext,
                                               ctx_attribs_31);
  if (context == kEglNoContext) {
    gles_minor = 0;
    const EGLint ctx_attribs_30[] = {
        kEglContextMajorVersion,
        3,
        kEglContextMinorVersion,
        0,
        kEglNone,
    };
    context = angle_.eglCreateContext(display, config, kEglNoContext,
                                      ctx_attribs_30);
  }
  if (context == kEglNoContext) {
    if (error_out != nullptr) {
      *error_out = FormatEglError("eglCreateContext (ES3.1/3.0) failed",
                                  angle_.eglGetError());
    }
    return false;
  }

  *out_config = config;
  *out_context = context;
  if (out_gles_minor != nullptr) {
    *out_gles_minor = gles_minor;
  }
  return true;
}

bool RuneGlTextureWindows::ProbeD3d11SharedHandleInterop(
    EGLDisplay display,
    EGLConfig config,
    EGLContext context,
    std::string* error_out) {
  if (d3d_device_ == nullptr ||
      angle_.eglCreatePbufferFromClientBuffer == nullptr) {
    if (error_out != nullptr) {
      *error_out =
          "D3D11 device or eglCreatePbufferFromClientBuffer unavailable";
    }
    return false;
  }

  D3D11_TEXTURE2D_DESC desc{};
  desc.Width = 1;
  desc.Height = 1;
  desc.MipLevels = 1;
  desc.ArraySize = 1;
  desc.Format = DXGI_FORMAT_B8G8R8A8_UNORM;
  desc.SampleDesc.Count = 1;
  desc.SampleDesc.Quality = 0;
  desc.Usage = D3D11_USAGE_DEFAULT;
  desc.BindFlags = D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE;
  desc.CPUAccessFlags = 0;
  desc.MiscFlags = D3D11_RESOURCE_MISC_SHARED;

  ID3D11Texture2D* tex = nullptr;
  HRESULT hr = d3d_device_->CreateTexture2D(&desc, nullptr, &tex);
  if (FAILED(hr) || tex == nullptr) {
    if (error_out != nullptr) {
      *error_out = FormatHresultError("1x1 probe CreateTexture2D failed", hr);
    }
    return false;
  }

  IDXGIResource* dxgi_resource = nullptr;
  hr = tex->QueryInterface(__uuidof(IDXGIResource),
                           reinterpret_cast<void**>(&dxgi_resource));
  if (FAILED(hr) || dxgi_resource == nullptr) {
    tex->Release();
    if (error_out != nullptr) {
      *error_out = FormatHresultError(
          "1x1 probe QueryInterface(IDXGIResource) failed", hr);
    }
    return false;
  }

  HANDLE shared_handle = nullptr;
  hr = dxgi_resource->GetSharedHandle(&shared_handle);
  dxgi_resource->Release();
  if (FAILED(hr) || shared_handle == nullptr) {
    tex->Release();
    if (error_out != nullptr) {
      *error_out = FormatHresultError(
          "1x1 probe IDXGIResource::GetSharedHandle failed", hr);
    }
    return false;
  }

  const EGLint pbuffer_attribs[] = {
      kEglWidth,
      1,
      kEglHeight,
      1,
      kEglTextureFormat,
      kEglTextureRgba,
      kEglTextureTarget,
      kEglTexture2D,
      kEglNone,
  };

  EGLSurface probe_surface = angle_.eglCreatePbufferFromClientBuffer(
      display, kEglD3DTexture2DShareHandleAngle,
      static_cast<EGLClientBuffer>(shared_handle), config, pbuffer_attribs);
  if (probe_surface == kEglNoSurface) {
    const EGLint egl_err = angle_.eglGetError();
    tex->Release();
    if (error_out != nullptr) {
      *error_out = FormatEglError(
          "1x1 probe eglCreatePbufferFromClientBuffer failed", egl_err);
    }
    return false;
  }

  if (angle_.eglMakeCurrent(display, probe_surface, probe_surface, context) !=
      kEglTrue) {
    const EGLint egl_err = angle_.eglGetError();
    angle_.eglDestroySurface(display, probe_surface);
    tex->Release();
    if (error_out != nullptr) {
      *error_out = FormatEglError("1x1 probe eglMakeCurrent failed", egl_err);
    }
    return false;
  }

  angle_.eglMakeCurrent(display, kEglNoSurface, kEglNoSurface, kEglNoContext);
  angle_.eglDestroySurface(display, probe_surface);
  tex->Release();
  return true;
}

bool RuneGlTextureWindows::TryInitializeVulkanBackend(int* out_gles_minor,
                                                      std::string* reason_out) {
  if (angle_.eglGetPlatformDisplayEXT == nullptr) {
    if (reason_out != nullptr) {
      *reason_out = "eglGetPlatformDisplayEXT is unavailable";
    }
    return false;
  }

  const EGLint display_attribs[] = {
      kEglPlatformAngleTypeAngle,
      kEglPlatformAngleTypeVulkanAngle,
      kEglNone,
  };
  EGLDisplay display = angle_.eglGetPlatformDisplayEXT(
      kEglPlatformAngleAngle, kEglDefaultDisplay, display_attribs);
  if (display == kEglNoDisplay) {
    if (reason_out != nullptr) {
      *reason_out = FormatEglError(
          "eglGetPlatformDisplayEXT(Vulkan) failed", angle_.eglGetError());
    }
    return false;
  }

  EGLint major = 0;
  EGLint minor = 0;
  if (angle_.eglInitialize(display, &major, &minor) != kEglTrue) {
    if (reason_out != nullptr) {
      *reason_out = FormatEglError("eglInitialize(Vulkan) failed",
                                   angle_.eglGetError());
    }
    return false;
  }

  EGLConfig config = nullptr;
  EGLContext context = kEglNoContext;
  int gles_minor = 0;
  std::string err;
  if (!ChooseEs3ConfigAndContext(display, &config, &context, &gles_minor,
                                 &err)) {
    // Do not call eglTerminate(display): kEglDefaultDisplay returns a
    // process-shared singleton EGLDisplay that may be in use by a sibling
    // RuneGlTextureWindows instance.
    if (reason_out != nullptr) {
      *reason_out = "Vulkan " + err;
    }
    return false;
  }

  if (!ProbeD3d11SharedHandleInterop(display, config, context, &err)) {
    angle_.eglMakeCurrent(display, kEglNoSurface, kEglNoSurface, kEglNoContext);
    angle_.eglDestroyContext(display, context);
    // Do not call eglTerminate(display) on the process-shared default display.
    if (reason_out != nullptr) {
      *reason_out = err;
    }
    return false;
  }

  egl_display_ = display;
  // kEglDefaultDisplay returns a process-shared singleton EGLDisplay; never
  // terminate it on instance shutdown (matching InitializeD3d11Backend's
  // default-display fallback).
  owns_egl_display_ = false;
  egl_config_ = config;
  egl_context_ = context;
  angle_backend_name_ = "Vulkan";
  gles_minor_version_ = gles_minor;
  if (out_gles_minor != nullptr) {
    *out_gles_minor = gles_minor;
  }
  return true;
}

bool RuneGlTextureWindows::InitializeD3d11Backend(int* out_gles_minor,
                                                  CreateError* error_out) {
  owns_egl_display_ = false;
  if (angle_.eglCreateDeviceANGLE != nullptr &&
      angle_.eglGetPlatformDisplayEXT != nullptr) {
    egl_device_ = angle_.eglCreateDeviceANGLE(kEglD3d11DeviceAngle,
                                              d3d_device_, nullptr);
    if (egl_device_ != kEglNoDeviceExt) {
      egl_display_ = angle_.eglGetPlatformDisplayEXT(kEglPlatformDeviceExt,
                                                     egl_device_, nullptr);
      if (egl_display_ != kEglNoDisplay) {
        owns_egl_display_ = true;
      } else {
        if (angle_.eglReleaseDeviceANGLE != nullptr) {
          angle_.eglReleaseDeviceANGLE(egl_device_);
        }
        egl_device_ = kEglNoDeviceExt;
      }
    }
  }
  if (egl_display_ == kEglNoDisplay &&
      angle_.eglGetPlatformDisplayEXT != nullptr) {
    const EGLint display_attribs[] = {
        kEglPlatformAngleTypeAngle,
        kEglPlatformAngleTypeD3D11Angle,
        kEglNone,
    };
    egl_display_ = angle_.eglGetPlatformDisplayEXT(
        kEglPlatformAngleAngle, kEglDefaultDisplay, display_attribs);
  }
  if (egl_display_ == kEglNoDisplay) {
    egl_display_ = angle_.eglGetDisplay(kEglDefaultDisplay);
  }
  if (egl_display_ == kEglNoDisplay) {
    if (error_out != nullptr) {
      error_out->code = "EGL_INIT_FAILED";
      error_out->message = FormatEglError(
          "eglGetPlatformDisplayEXT(D3D11) failed", angle_.eglGetError());
    }
    return false;
  }

  EGLint major = 0;
  EGLint minor = 0;
  if (angle_.eglInitialize(egl_display_, &major, &minor) != kEglTrue) {
    if (error_out != nullptr) {
      error_out->code = "EGL_INIT_FAILED";
      error_out->message =
          FormatEglError("eglInitialize(D3D11) failed", angle_.eglGetError());
    }
    egl_display_ = kEglNoDisplay;
    owns_egl_display_ = false;
    return false;
  }

  int gles_minor = 0;
  std::string err;
  if (!ChooseEs3ConfigAndContext(egl_display_, &egl_config_, &egl_context_,
                                 &gles_minor, &err)) {
    if (error_out != nullptr) {
      error_out->code = "EGL_CONTEXT_FAILED";
      error_out->message = err;
    }
    return false;
  }

  angle_backend_name_ = "D3D11";
  gles_minor_version_ = gles_minor;
  if (out_gles_minor != nullptr) {
    *out_gles_minor = gles_minor;
  }
  return true;
}

bool RuneGlTextureWindows::InitializeOnRenderThread(CreateError* error_out) {
  std::string angle_err;
  if (!angle_.Load(&angle_err)) {
    if (error_out != nullptr) {
      error_out->code = "ANGLE_NOT_FOUND";
      error_out->message = angle_err;
    }
    return false;
  }

  if (!LoadHubSymbols(error_out)) {
    return false;
  }

  const D3D_FEATURE_LEVEL feature_levels[] = {
      D3D_FEATURE_LEVEL_11_1,
      D3D_FEATURE_LEVEL_11_0,
      D3D_FEATURE_LEVEL_10_1,
      D3D_FEATURE_LEVEL_10_0,
  };
  D3D_FEATURE_LEVEL actual_level = D3D_FEATURE_LEVEL_11_0;
  UINT device_flags = D3D11_CREATE_DEVICE_BGRA_SUPPORT;

  HRESULT hr = D3D11CreateDevice(
      nullptr, D3D_DRIVER_TYPE_HARDWARE, nullptr, device_flags, feature_levels,
      static_cast<UINT>(sizeof(feature_levels) / sizeof(feature_levels[0])),
      D3D11_SDK_VERSION, &d3d_device_, &actual_level, &d3d_context_);
  if (FAILED(hr)) {
    // Fallback without D3D_FEATURE_LEVEL_11_1 for older drivers.
    hr = D3D11CreateDevice(
        nullptr, D3D_DRIVER_TYPE_HARDWARE, nullptr, device_flags,
        feature_levels + 1,
        static_cast<UINT>(sizeof(feature_levels) / sizeof(feature_levels[0]) -
                          1),
        D3D11_SDK_VERSION, &d3d_device_, &actual_level, &d3d_context_);
  }
  if (FAILED(hr) || d3d_device_ == nullptr) {
    if (error_out != nullptr) {
      error_out->code = "D3D11_INIT_FAILED";
      error_out->message = FormatHresultError("D3D11CreateDevice failed", hr);
    }
    return false;
  }

  std::string mode_name;
  const AngleBackendPreference pref = ReadAngleBackendPreference(&mode_name);
  std::string fallback_reason;
  int gles_minor = 0;

  if (pref == AngleBackendPreference::kAuto) {
    if (!TryInitializeVulkanBackend(&gles_minor, &fallback_reason)) {
      LogAngleInfo("ANGLE Vulkan unavailable (" + fallback_reason +
                   "); falling back to D3D11");
      if (!InitializeD3d11Backend(&gles_minor, error_out)) {
        return false;
      }
    }
  } else if (pref == AngleBackendPreference::kVulkan) {
    std::string vulkan_err;
    if (!TryInitializeVulkanBackend(&gles_minor, &vulkan_err)) {
      LogAngleInfo("ANGLE Vulkan forced via RUNE_ANGLE_BACKEND=vulkan failed: " +
                   vulkan_err);
      if (error_out != nullptr) {
        error_out->code = "ANGLE_VULKAN_FAILED";
        error_out->message = vulkan_err;
      }
      return false;
    }
  } else {
    if (!InitializeD3d11Backend(&gles_minor, error_out)) {
      return false;
    }
  }

  if (!options_.cache_dir.empty()) {
    angle_.ConfigureBlobCache(egl_display_, options_.cache_dir);
  }

  std::shared_ptr<SurfaceSlot> initial_slots[2];
  std::string slot_err;
  if (!CreateDoubleBufferedSlots(desired_width_, desired_height_, initial_slots,
                                 &slot_err)) {
    if (error_out != nullptr) {
      error_out->code = "SURFACE_CREATE_FAILED";
      error_out->message = slot_err;
    }
    return false;
  }

  if (angle_.eglMakeCurrent(egl_display_, initial_slots[0]->egl_surface,
                            initial_slots[0]->egl_surface,
                            egl_context_) != kEglTrue) {
    DestroySlotEglSurface(initial_slots[0].get());
    DestroySlotEglSurface(initial_slots[1].get());
    if (error_out != nullptr) {
      error_out->code = "EGL_MAKE_CURRENT_FAILED";
      error_out->message =
          FormatEglError("eglMakeCurrent failed", angle_.eglGetError());
    }
    return false;
  }

  const std::string gl_renderer = SafeGlString(angle_, kGlRenderer);
  const std::string gl_version = SafeGlString(angle_, kGlVersion);
  std::string summary = "ANGLE backend=" + angle_backend_name_ +
                        " (RUNE_ANGLE_BACKEND=" + mode_name + "), GLES 3." +
                        std::to_string(gles_minor);
  if (!fallback_reason.empty()) {
    summary += ", fallback_reason=\"" + fallback_reason + "\"";
  }
  summary += ", GL_RENDERER=\"" + gl_renderer + "\", GL_VERSION=\"" +
             gl_version + "\"";
  LogAngleInfo(summary);

  const char* shader_dir =
      options_.shader_dir.empty() ? nullptr : options_.shader_dir.c_str();
  const char* asset_dir =
      options_.asset_dir.empty() ? nullptr : options_.asset_dir.c_str();
  const char* cache_dir =
      options_.cache_dir.empty() ? nullptr : options_.cache_dir.c_str();

  rust_renderer_ = hub_.create(shader_dir, asset_dir, cache_dir);
  if (rust_renderer_ == nullptr) {
    angle_.eglMakeCurrent(egl_display_, kEglNoSurface, kEglNoSurface,
                          kEglNoContext);
    DestroySlotEglSurface(initial_slots[0].get());
    DestroySlotEglSurface(initial_slots[1].get());
    if (error_out != nullptr) {
      error_out->code = "CREATE_FAILED";
      error_out->message = "rune_gl_create returned null";
    }
    return false;
  }

  if (!options_.scene_id.empty()) {
    const int32_t rc = hub_.set_scene(rust_renderer_, options_.scene_id.c_str());
    if (rc != 0) {
      g_tls_angle_loader = &angle_;
      hub_.destroy(rust_renderer_, &ResolveCurrentThreadGlProc);
      g_tls_angle_loader = nullptr;
      rust_renderer_ = nullptr;
      angle_.eglMakeCurrent(egl_display_, kEglNoSurface, kEglNoSurface,
                            kEglNoContext);
      DestroySlotEglSurface(initial_slots[0].get());
      DestroySlotEglSurface(initial_slots[1].get());
      if (error_out != nullptr) {
        error_out->code = "SET_SCENE_FAILED";
        error_out->message =
            "rune_gl_set_scene failed for '" + options_.scene_id + "'";
      }
      return false;
    }
  }

  {
    std::lock_guard<std::mutex> lock(mutex_);
    slots_[0] = std::move(initial_slots[0]);
    slots_[1] = std::move(initial_slots[1]);
    active_width_ = desired_width_;
    active_height_ = desired_height_;
    front_index_ = 0;
    has_rendered_frame_ = false;
  }

  return true;
}

void RuneGlTextureWindows::ShutdownOnRenderThread() {
  // Destroy Rust GL resources while the ANGLE EGLContext is still current.
  if (rust_renderer_ != nullptr && hub_.destroy != nullptr) {
    if (egl_display_ != kEglNoDisplay && egl_context_ != kEglNoContext &&
        slots_[0] != nullptr && slots_[0]->egl_surface != kEglNoSurface) {
      angle_.eglMakeCurrent(egl_display_, slots_[0]->egl_surface,
                            slots_[0]->egl_surface, egl_context_);
      g_tls_angle_loader = &angle_;
      hub_.destroy(rust_renderer_, &ResolveCurrentThreadGlProc);
      g_tls_angle_loader = nullptr;
    } else {
      hub_.destroy(rust_renderer_, nullptr);
    }
    rust_renderer_ = nullptr;
  }

  if (egl_display_ != kEglNoDisplay && angle_.eglMakeCurrent != nullptr) {
    angle_.eglMakeCurrent(egl_display_, kEglNoSurface, kEglNoSurface,
                          kEglNoContext);
  }

  {
    std::lock_guard<std::mutex> lock(mutex_);
    for (int i = 0; i < 2; ++i) {
      if (slots_[i] != nullptr) {
        DestroySlotEglSurface(slots_[i].get());
        slots_[i].reset();
      }
    }
    for (auto& slot : retired_slots_) {
      DestroySlotEglSurface(slot.get());
    }
    retired_slots_.clear();
    has_rendered_frame_ = false;
  }

  if (egl_context_ != kEglNoContext && egl_display_ != kEglNoDisplay &&
      angle_.eglDestroyContext != nullptr) {
    angle_.eglDestroyContext(egl_display_, egl_context_);
    egl_context_ = kEglNoContext;
  }

  if (owns_egl_display_ && egl_display_ != kEglNoDisplay &&
      angle_.eglTerminate != nullptr) {
    angle_.eglTerminate(egl_display_);
  }
  egl_display_ = kEglNoDisplay;
  owns_egl_display_ = false;

  if (egl_device_ != kEglNoDeviceExt) {
    if (angle_.eglReleaseDeviceANGLE != nullptr) {
      angle_.eglReleaseDeviceANGLE(egl_device_);
    }
    egl_device_ = kEglNoDeviceExt;
  }

  if (angle_.eglReleaseThread != nullptr) {
    angle_.eglReleaseThread();
  }

  SafeRelease(&d3d_context_);
  SafeRelease(&d3d_device_);

  UnloadHubSymbols();
  angle_.Unload();
}

void RuneGlTextureWindows::RenderThreadMain() {
  CreateError err;
  const bool ok = InitializeOnRenderThread(&err);

  {
    std::lock_guard<std::mutex> lock(mutex_);
    init_ok_ = ok;
    init_error_ = std::move(err);
    init_done_ = true;
  }
  cv_.notify_all();

  if (!ok) {
    ShutdownOnRenderThread();
    return;
  }

  g_tls_angle_loader = &angle_;
  uint64_t render_error_count = 0;

  for (;;) {
    uint32_t target_w = 0;
    uint32_t target_h = 0;
    std::string scene_to_set;
    bool apply_scene = false;
    bool run_warmup_begin = false;
    uint32_t warmup_tier = 2;
    bool run_warmup_step = false;
    bool should_resize = false;

    {
      std::unique_lock<std::mutex> lock(mutex_);
      const auto has_pending_resize = [this]() {
        return (desired_width_ != active_width_ ||
                desired_height_ != active_height_) &&
               (desired_width_ != failed_resize_width_ ||
                desired_height_ != failed_resize_height_);
      };
      cv_.wait(lock, [this, &has_pending_resize]() {
        return stopping_ || frame_requested_ || has_pending_scene_ ||
               warmup_begin_pending_ || warmup_active_ ||
               has_reapable_retired_ || has_pending_resize();
      });

      if (stopping_) {
        break;
      }

      should_resize = has_pending_resize();
      const bool should_render = frame_requested_ || has_pending_scene_ ||
                                 warmup_begin_pending_ || warmup_active_ ||
                                 should_resize;
      frame_requested_ = false;
      target_w = desired_width_;
      target_h = desired_height_;
      if (has_pending_scene_) {
        scene_to_set = std::move(pending_scene_id_);
        pending_scene_id_.clear();
        has_pending_scene_ = false;
        apply_scene = true;
      }
      run_warmup_begin = warmup_begin_pending_;
      warmup_tier = pending_warmup_tier_;
      warmup_begin_pending_ = false;
      run_warmup_step = warmup_active_;
      has_reapable_retired_ = false;
      ReapRetiredSlotsLocked();
      if (!should_render) {
        continue;
      }
    }

    if (apply_scene && rust_renderer_ != nullptr && hub_.set_scene != nullptr) {
      hub_.set_scene(rust_renderer_, scene_to_set.c_str());
    }

    if (run_warmup_step && rust_renderer_ != nullptr) {
      std::shared_ptr<SurfaceSlot> ctx_slot;
      {
        std::lock_guard<std::mutex> lock(mutex_);
        ctx_slot = slots_[0] != nullptr ? slots_[0] : slots_[1];
      }
      if (ctx_slot != nullptr && ctx_slot->egl_surface != kEglNoSurface &&
          angle_.eglMakeCurrent(egl_display_, ctx_slot->egl_surface,
                                ctx_slot->egl_surface,
                                egl_context_) == kEglTrue) {
        WarmupProgress progress{};
        if (run_warmup_begin && hub_.warmup_begin != nullptr) {
          hub_.warmup_begin(rust_renderer_, warmup_tier, &progress);
        }
        if (hub_.warmup_step != nullptr) {
          const int32_t step_rc = hub_.warmup_step(
              rust_renderer_, &ResolveCurrentThreadGlProc, &progress);
          if (step_rc != 0) {
            progress.is_complete = 1;
            progress.progress = 1.0f;
            progress.eta_seconds = 0.0f;
            progress.current_scene_id = -1;
          }
        } else {
          progress.is_complete = 1;
          progress.progress = 1.0f;
          progress.eta_seconds = 0.0f;
          progress.current_scene_id = -1;
        }
        const bool done = progress.is_complete != 0;
        {
          std::lock_guard<std::mutex> lock(mutex_);
          warmup_progress_ = progress;
          warmup_has_progress_ = true;
          if (done && !warmup_begin_pending_) {
            warmup_active_ = false;
          }
        }
        if (!done) {
          continue;
        }
      } else {
        std::lock_guard<std::mutex> lock(mutex_);
        warmup_progress_ = WarmupProgress{0, 0, 1.0f, 0.0f, -1, 1};
        warmup_has_progress_ = true;
        if (!warmup_begin_pending_) {
          warmup_active_ = false;
        }
      }
    }

    if (should_resize) {
      std::shared_ptr<SurfaceSlot> new_slots[2];
      std::string resize_err;
      if (CreateDoubleBufferedSlots(target_w, target_h, new_slots,
                                    &resize_err)) {
        // Bind one of the new surfaces before retiring/destroying old ones.
        angle_.eglMakeCurrent(egl_display_, new_slots[0]->egl_surface,
                              new_slots[0]->egl_surface, egl_context_);
        std::lock_guard<std::mutex> lock(mutex_);
        for (int i = 0; i < 2; ++i) {
          if (slots_[i] != nullptr) {
            slots_[i]->retired = true;
            if (slots_[i]->flutter_refs == 0) {
              DestroySlotEglSurface(slots_[i].get());
            } else {
              retired_slots_.push_back(std::move(slots_[i]));
            }
          }
          slots_[i] = std::move(new_slots[i]);
        }
        active_width_ = target_w;
        active_height_ = target_h;
        failed_resize_width_ = 0;
        failed_resize_height_ = 0;
        front_index_ = 0;
        has_rendered_frame_ = false;
      } else {
        uint64_t err_count = 0;
        {
          std::lock_guard<std::mutex> lock(mutex_);
          failed_resize_width_ = target_w;
          failed_resize_height_ = target_h;
          err_count = ++resize_error_log_count_;
        }
        if (err_count <= 5u || (err_count % 60u) == 0u) {
          LogAngleInfo("Resize to " + std::to_string(target_w) + "x" +
                       std::to_string(target_h) + " failed (count=" +
                       std::to_string(err_count) + "): " + resize_err);
        }
      }
    }

    std::shared_ptr<SurfaceSlot> back_slot;
    int back_index = 0;
    {
      std::lock_guard<std::mutex> lock(mutex_);
      back_index = has_rendered_frame_ ? (1 - front_index_) : 0;
      if (slots_[back_index] != nullptr &&
          slots_[back_index]->flutter_refs == 0) {
        back_slot = slots_[back_index];
      }
    }

    if (back_slot == nullptr || back_slot->egl_surface == kEglNoSurface) {
      continue;
    }

    if (angle_.eglMakeCurrent(egl_display_, back_slot->egl_surface,
                              back_slot->egl_surface,
                              egl_context_) != kEglTrue) {
      continue;
    }

    // Y-orientation proof (flags = 0 -> uFlipYHeight = 0.0):
    // 1. All visualizer-gl scenes store scene top (sky) at row 0 (v = 0.0,
    //    gl_FragCoord.y = 0.5) of their offscreen output texture.
    // 2. With uFlipYHeight = 0.0, composite.frag, upscalers, and blits write
    //    scene top to row 0 (gl_FragCoord.y = 0.5) of the bound EGL pbuffer.
    // 3. EGL_D3D_TEXTURE_2D_SHARE_HANDLE_ANGLE wraps the shared ID3D11Texture2D
    //    without a SwapChain11 flip, so GL row 0 maps directly to D3D11 row 0,
    //    which Flutter's DXGI shared surface displays at the top of the widget.
    const int32_t rc = hub_.render_to_surface(
        rust_renderer_, back_slot->width, back_slot->height, kSurfaceFlagNone,
        &ResolveCurrentThreadGlProc);
    // rc == 1: frame presented; rc == 0: T0 AB-frame Phase A deferred (skip
    // swap/present); rc < 0: render error.
    if (rc < 0) {
      ++render_error_count;
      if (render_error_count <= 5u || (render_error_count % 60u) == 0u) {
        LogAngleInfo("rune_gl_render_to_surface failed (rc=" +
                     std::to_string(rc) + ", count=" +
                     std::to_string(render_error_count) + ")");
      }
      continue;
    }
    if (rc != 1) {
      continue;
    }

    if (angle_backend_name_ != "D3D11") {
      // Cross-API sync (ANGLE Vulkan -> Flutter D3D11 compositor): wait for
      // GPU commands on the shared texture to complete before presenting.
      constexpr GLuint64 kSyncTimeoutNs = 1000000000ull;
      bool synced = false;
      if (angle_.glFenceSync != nullptr &&
          angle_.glClientWaitSync != nullptr &&
          angle_.glDeleteSync != nullptr) {
        GLsync sync = angle_.glFenceSync(kGlSyncGpuCommandsComplete, 0u);
        if (sync != nullptr) {
          const GLenum wait_res = angle_.glClientWaitSync(
              sync, kGlSyncFlushCommandsBit, kSyncTimeoutNs);
          angle_.glDeleteSync(sync);
          synced = (wait_res == kGlAlreadySignaled ||
                    wait_res == kGlConditionSatisfied);
        }
      }
      if (!synced && angle_.glFinish != nullptr) {
        angle_.glFinish();
      }
    } else if (angle_.glFlush != nullptr) {
      // Flush ANGLE's D3D11 device context so the shared texture commands are
      // visible to Flutter's D3D11 device before notifying the registrar.
      angle_.glFlush();
    }

    int64_t notify_texture_id = -1;
    {
      std::lock_guard<std::mutex> lock(mutex_);
      if (!stopping_ && slots_[back_index] == back_slot) {
        front_index_ = back_index;
        has_rendered_frame_ = true;
        notify_texture_id = texture_id_;
      }
    }

    if (notify_texture_id >= 0 && registrar_ != nullptr) {
      FlutterDesktopTextureRegistrarMarkExternalTextureFrameAvailable(
          registrar_, notify_texture_id);
    }
  }

  g_tls_angle_loader = nullptr;
  ShutdownOnRenderThread();
}

const FlutterDesktopGpuSurfaceDescriptor*
RuneGlTextureWindows::ObtainSurfaceDescriptor(size_t /*width*/,
                                              size_t /*height*/,
                                              void* user_data) {
  if (user_data == nullptr) {
    return nullptr;
  }
  auto* holder =
      static_cast<std::shared_ptr<RuneGlTextureWindows>*>(user_data);
  std::shared_ptr<RuneGlTextureWindows> self = *holder;
  if (self == nullptr) {
    return nullptr;
  }

  std::shared_ptr<SurfaceSlot> front;
  ID3D11Texture2D* tex_ref = nullptr;
  ID3D11Device* dev_ref = nullptr;

  {
    std::lock_guard<std::mutex> lock(self->mutex_);
    if (self->stopping_ || self->disposed_ || !self->has_rendered_frame_) {
      return nullptr;
    }
    front = self->slots_[self->front_index_];
    if (front == nullptr || front->d3d_texture == nullptr ||
        front->shared_handle == nullptr || self->d3d_device_ == nullptr) {
      return nullptr;
    }
    front->flutter_refs += 1;
    tex_ref = front->d3d_texture;
    tex_ref->AddRef();
    dev_ref = self->d3d_device_;
    dev_ref->AddRef();
  }

  auto* lease = new DescriptorLease();
  lease->owner = std::move(self);
  lease->slot = std::move(front);
  lease->d3d_texture_ref = tex_ref;
  lease->d3d_device_ref = dev_ref;
  lease->descriptor.struct_size = sizeof(FlutterDesktopGpuSurfaceDescriptor);
  lease->descriptor.handle = lease->slot->shared_handle;
  lease->descriptor.width = lease->slot->width;
  lease->descriptor.height = lease->slot->height;
  lease->descriptor.visible_width = lease->slot->width;
  lease->descriptor.visible_height = lease->slot->height;
  lease->descriptor.format = kFlutterDesktopPixelFormatBGRA8888;
  lease->descriptor.release_callback =
      &RuneGlTextureWindows::ReleaseSurfaceDescriptor;
  lease->descriptor.release_context = lease;

  return &lease->descriptor;
}

void RuneGlTextureWindows::ReleaseSurfaceDescriptor(void* release_context) {
  auto* lease = static_cast<DescriptorLease*>(release_context);
  if (lease == nullptr) {
    return;
  }

  bool should_wake = false;
  if (lease->owner != nullptr && lease->slot != nullptr) {
    std::lock_guard<std::mutex> lock(lease->owner->mutex_);
    if (lease->slot->flutter_refs > 0) {
      lease->slot->flutter_refs -= 1;
    }
    if (lease->slot->retired && lease->slot->flutter_refs == 0) {
      lease->owner->has_reapable_retired_ = true;
      should_wake = true;
    }
  }
  if (should_wake) {
    lease->owner->cv_.notify_one();
  }

  SafeRelease(&lease->d3d_texture_ref);
  SafeRelease(&lease->d3d_device_ref);
  delete lease;
}

void RuneGlTextureWindows::OnTextureUnregistered(void* user_data) {
  auto* holder =
      static_cast<std::shared_ptr<RuneGlTextureWindows>*>(user_data);
  delete holder;
}

}  // namespace rune_gl
