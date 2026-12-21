#include "RuneGlTextureMacos.h"

#include <CoreFoundation/CoreFoundation.h>
#include <IOSurface/IOSurface.h>
#include <OpenGL/CGLIOSurface.h>
#include <dlfcn.h>

#include <cstdio>
#include <utility>

namespace rune_gl {

namespace {

constexpr uint32_t kSurfaceFlagNone = 0u;

uint32_t ClampDimension(uint32_t value) {
  if (value < 2u) {
    return 2u;
  }
  if (value > 8192u) {
    return 8192u;
  }
  return value & ~1u;
}

std::string FormatCglError(const char* prefix, CGLError err) {
  char buf[192] = {};
  const char* desc = CGLErrorString(err);
  std::snprintf(buf, sizeof(buf), "%s (CGL error %d: %s)", prefix,
                static_cast<int>(err), desc != nullptr ? desc : "unknown");
  return std::string(buf);
}

std::string FormatCvError(const char* prefix, CVReturn status) {
  char buf[160] = {};
  std::snprintf(buf, sizeof(buf), "%s (CVReturn %d)", prefix,
                static_cast<int>(status));
  return std::string(buf);
}

template <typename Fn>
bool ResolveSymbol(void* handle, const char* name, Fn* out) {
  void* sym = dlsym(handle, name);
  if (sym == nullptr) {
    return false;
  }
  *out = reinterpret_cast<Fn>(sym);
  return true;
}

bool ResolveAllHubSymbols(void* source,
                          void* (**create_out)(const char*,
                                               const char*,
                                               const char*),
                          void (**destroy_out)(void*,
                                               const void* (*)(const char*)),
                          int32_t (**set_scene_out)(void*, const char*),
                          int32_t (**render_to_fbo_out)(
                              void*,
                              uint32_t,
                              uint32_t,
                              uint32_t,
                              uint32_t,
                              const void* (*)(const char*))) {
  return ResolveSymbol(source, "rune_gl_create", create_out) &&
         ResolveSymbol(source, "rune_gl_destroy", destroy_out) &&
         ResolveSymbol(source, "rune_gl_set_scene", set_scene_out) &&
         ResolveSymbol(source, "rune_gl_render_to_fbo", render_to_fbo_out);
}

void* GetOpenGlFrameworkHandle() {
  static void* handle = []() -> void* {
    return dlopen("/System/Library/Frameworks/OpenGL.framework/OpenGL",
                  RTLD_LAZY | RTLD_LOCAL);
  }();
  return handle;
}

}  // namespace

RuneGlTextureMacos::RuneGlTextureMacos(CreateOptions options)
    : options_(std::move(options)),
      desired_width_(ClampDimension(options_.width)),
      desired_height_(ClampDimension(options_.height)) {}

RuneGlTextureMacos::~RuneGlTextureMacos() {
  Dispose();
}

std::shared_ptr<RuneGlTextureMacos> RuneGlTextureMacos::Create(
    const CreateOptions& options,
    CreateError* error_out) {
  auto instance = std::shared_ptr<RuneGlTextureMacos>(
      new RuneGlTextureMacos(options));
  if (!instance->StartAndWaitForInit(error_out)) {
    return nullptr;
  }
  return instance;
}

bool RuneGlTextureMacos::StartAndWaitForInit(CreateError* error_out) {
  render_thread_ = std::thread(&RuneGlTextureMacos::RenderThreadMain, this);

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

void RuneGlTextureMacos::SetFrameAvailableCallback(
    FrameAvailableCallback callback) {
  std::lock_guard<std::mutex> lock(front_mutex_);
  frame_available_cb_ = std::move(callback);
}

void RuneGlTextureMacos::Resize(uint32_t width, uint32_t height) {
  const uint32_t clamped_w = ClampDimension(width);
  const uint32_t clamped_h = ClampDimension(height);
  bool should_notify = false;
  {
    std::lock_guard<std::mutex> lock(mutex_);
    if (stopping_ || disposed_) {
      return;
    }
    if (clamped_w != desired_width_ || clamped_h != desired_height_) {
      desired_width_ = clamped_w;
      desired_height_ = clamped_h;
      resize_pending_ = true;
      frame_requested_ = true;
      should_notify = true;
    }
  }
  if (should_notify) {
    cv_.notify_one();
  }
}

bool RuneGlTextureMacos::SetScene(const std::string& scene_id,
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
        *error_out = "RuneGlTextureMacos is disposed";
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

void RuneGlTextureMacos::RequestFrame() {
  {
    std::lock_guard<std::mutex> lock(mutex_);
    if (stopping_ || disposed_) {
      return;
    }
    frame_requested_ = true;
  }
  cv_.notify_one();
}

bool RuneGlTextureMacos::StartWarmup(uint32_t tier,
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
        *error_out = "RuneGlTextureMacos is disposed";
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

bool RuneGlTextureMacos::GetWarmupProgress(WarmupProgress* out_progress,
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

void RuneGlTextureMacos::Dispose() {
  {
    std::lock_guard<std::mutex> front_lock(front_mutex_);
    front_disposed_ = true;
    frame_available_cb_ = nullptr;
  }
  {
    std::lock_guard<std::mutex> lock(mutex_);
    if (disposed_) {
      return;
    }
    disposed_ = true;
    stopping_ = true;
  }
  cv_.notify_all();

  if (render_thread_.joinable()) {
    render_thread_.join();
  }
}

CVPixelBufferRef RuneGlTextureMacos::CopyPixelBuffer() {
  std::lock_guard<std::mutex> lock(front_mutex_);
  if (front_disposed_ || !has_rendered_frame_) {
    return nullptr;
  }
  const auto& front = slots_[front_index_];
  if (front == nullptr || front->pixel_buffer == nullptr) {
    return nullptr;
  }
  return CVPixelBufferRetain(front->pixel_buffer);
}

const void* RuneGlTextureMacos::ResolveGlProcAddr(const char* name) {
  if (name == nullptr) {
    return nullptr;
  }
  void* gl_handle = GetOpenGlFrameworkHandle();
  if (gl_handle != nullptr) {
    void* sym = dlsym(gl_handle, name);
    if (sym != nullptr) {
      return sym;
    }
  }
  return dlsym(RTLD_DEFAULT, name);
}

bool RuneGlTextureMacos::LoadHubSymbols(CreateError* error_out) {
  HubSymbols syms{};

  // First try RTLD_DEFAULT: covers macOS staticlib builds where libhub is
  // linked directly into the Runner binary or already loaded globally.
  if (ResolveAllHubSymbols(RTLD_DEFAULT, &syms.create, &syms.destroy,
                           &syms.set_scene, &syms.render_to_fbo)) {
    ResolveSymbol(RTLD_DEFAULT, "rune_gl_warmup_begin", &syms.warmup_begin);
    ResolveSymbol(RTLD_DEFAULT, "rune_gl_warmup_step", &syms.warmup_step);
    ResolveSymbol(RTLD_DEFAULT, "rune_gl_warmup_get_progress",
                  &syms.warmup_get_progress);
    hub_ = syms;
    return true;
  }

  // Fallback to explicit dlopen paths for dynamic libhub builds.
  static constexpr const char* kCandidatePaths[] = {
      "@executable_path/../Frameworks/libhub.dylib",
      "libhub.dylib",
      "@executable_path/../Frameworks/hub.framework/hub",
      "hub.framework/hub",
      "@executable_path/../Frameworks/libhub.framework/libhub",
      "libhub.framework/libhub",
      "@rpath/libhub.dylib",
  };

  for (const char* path : kCandidatePaths) {
    void* handle = dlopen(path, RTLD_LAZY | RTLD_NOLOAD);
    bool owns = false;
    if (handle == nullptr) {
      handle = dlopen(path, RTLD_LAZY);
      owns = (handle != nullptr);
    }
    if (handle == nullptr) {
      continue;
    }
    if (ResolveAllHubSymbols(handle, &syms.create, &syms.destroy,
                             &syms.set_scene, &syms.render_to_fbo)) {
      ResolveSymbol(handle, "rune_gl_warmup_begin", &syms.warmup_begin);
      ResolveSymbol(handle, "rune_gl_warmup_step", &syms.warmup_step);
      ResolveSymbol(handle, "rune_gl_warmup_get_progress",
                    &syms.warmup_get_progress);
      syms.handle = handle;
      syms.owns_handle = owns;
      hub_ = syms;
      return true;
    }
    if (owns) {
      dlclose(handle);
    }
  }

  if (error_out != nullptr) {
    error_out->code = "HUB_LOAD_FAILED";
    error_out->message =
        "Could not resolve required rune_gl_* FFI symbols from process or "
        "libhub.dylib";
  }
  return false;
}

void RuneGlTextureMacos::UnloadHubSymbols() {
  if (hub_.owns_handle && hub_.handle != nullptr) {
    dlclose(hub_.handle);
  }
  hub_ = HubSymbols{};
}

bool RuneGlTextureMacos::CreateCglContext(CreateError* error_out) {
  const CGLPixelFormatAttribute accelerated_attribs[] = {
      kCGLPFAOpenGLProfile,
      static_cast<CGLPixelFormatAttribute>(kCGLOGLPVersion_3_2_Core),
      kCGLPFAAccelerated,
      kCGLPFAColorSize,
      static_cast<CGLPixelFormatAttribute>(24),
      kCGLPFAAlphaSize,
      static_cast<CGLPixelFormatAttribute>(8),
      kCGLPFAAllowOfflineRenderers,
      static_cast<CGLPixelFormatAttribute>(0),
  };

  CGLPixelFormatObj pix = nullptr;
  GLint npix = 0;
  CGLError err = CGLChoosePixelFormat(accelerated_attribs, &pix, &npix);
  if (err != kCGLNoError || pix == nullptr || npix == 0) {
    if (pix != nullptr) {
      CGLDestroyPixelFormat(pix);
      pix = nullptr;
    }
    // Software/fallback pixel format without kCGLPFAAccelerated for headless
    // or virtualized environments.
    const CGLPixelFormatAttribute fallback_attribs[] = {
        kCGLPFAOpenGLProfile,
        static_cast<CGLPixelFormatAttribute>(kCGLOGLPVersion_3_2_Core),
        kCGLPFAColorSize,
        static_cast<CGLPixelFormatAttribute>(24),
        kCGLPFAAlphaSize,
        static_cast<CGLPixelFormatAttribute>(8),
        kCGLPFAAllowOfflineRenderers,
        static_cast<CGLPixelFormatAttribute>(0),
    };
    err = CGLChoosePixelFormat(fallback_attribs, &pix, &npix);
  }

  if (err != kCGLNoError || pix == nullptr || npix == 0) {
    if (pix != nullptr) {
      CGLDestroyPixelFormat(pix);
    }
    if (error_out != nullptr) {
      error_out->code = "CGL_PIXEL_FORMAT_FAILED";
      error_out->message = FormatCglError("CGLChoosePixelFormat failed", err);
    }
    return false;
  }

  err = CGLCreateContext(pix, nullptr, &cgl_ctx_);
  CGLDestroyPixelFormat(pix);
  if (err != kCGLNoError || cgl_ctx_ == nullptr) {
    cgl_ctx_ = nullptr;
    if (error_out != nullptr) {
      error_out->code = "CGL_CONTEXT_FAILED";
      error_out->message = FormatCglError("CGLCreateContext failed", err);
    }
    return false;
  }

  err = CGLSetCurrentContext(cgl_ctx_);
  if (err != kCGLNoError) {
    CGLDestroyContext(cgl_ctx_);
    cgl_ctx_ = nullptr;
    if (error_out != nullptr) {
      error_out->code = "CGL_MAKE_CURRENT_FAILED";
      error_out->message = FormatCglError("CGLSetCurrentContext failed", err);
    }
    return false;
  }

  return true;
}

bool RuneGlTextureMacos::CreateSurfaceSlot(
    uint32_t width,
    uint32_t height,
    std::unique_ptr<SurfaceSlot>* out_slot,
    std::string* error_out) {
  CFDictionaryRef empty_io_props = CFDictionaryCreate(
      kCFAllocatorDefault, nullptr, nullptr, 0, &kCFTypeDictionaryKeyCallBacks,
      &kCFTypeDictionaryValueCallBacks);
  if (empty_io_props == nullptr) {
    if (error_out != nullptr) {
      *error_out = "CFDictionaryCreate failed for IOSurface properties";
    }
    return false;
  }
  const void* keys[3] = {
      kCVPixelBufferIOSurfacePropertiesKey,
      kCVPixelBufferMetalCompatibilityKey,
      kCVPixelBufferOpenGLCompatibilityKey,
  };
  const void* values[3] = {
      empty_io_props,
      kCFBooleanTrue,
      kCFBooleanTrue,
  };
  CFDictionaryRef attrs = CFDictionaryCreate(
      kCFAllocatorDefault, keys, values, 3, &kCFTypeDictionaryKeyCallBacks,
      &kCFTypeDictionaryValueCallBacks);
  if (attrs == nullptr) {
    CFRelease(empty_io_props);
    if (error_out != nullptr) {
      *error_out = "CFDictionaryCreate failed for pixel buffer attributes";
    }
    return false;
  }

  CVPixelBufferRef pixel_buffer = nullptr;
  const CVReturn cv_status = CVPixelBufferCreate(
      kCFAllocatorDefault, width, height, kCVPixelFormatType_32BGRA, attrs,
      &pixel_buffer);
  if (attrs != nullptr) {
    CFRelease(attrs);
  }
  if (empty_io_props != nullptr) {
    CFRelease(empty_io_props);
  }

  if (cv_status != kCVReturnSuccess || pixel_buffer == nullptr) {
    if (error_out != nullptr) {
      *error_out = FormatCvError("CVPixelBufferCreate failed", cv_status);
    }
    return false;
  }

  IOSurfaceRef surface = CVPixelBufferGetIOSurface(pixel_buffer);
  if (surface == nullptr) {
    CVPixelBufferRelease(pixel_buffer);
    if (error_out != nullptr) {
      *error_out = "CVPixelBufferGetIOSurface returned null";
    }
    return false;
  }

  GLuint tex_rect = 0;
  glGenTextures(1, &tex_rect);
  if (tex_rect == 0) {
    CVPixelBufferRelease(pixel_buffer);
    if (error_out != nullptr) {
      *error_out = "glGenTextures failed for IOSurface slot";
    }
    return false;
  }

  glBindTexture(GL_TEXTURE_RECTANGLE, tex_rect);
  glTexParameteri(GL_TEXTURE_RECTANGLE, GL_TEXTURE_MIN_FILTER, GL_LINEAR);
  glTexParameteri(GL_TEXTURE_RECTANGLE, GL_TEXTURE_MAG_FILTER, GL_LINEAR);
  glTexParameteri(GL_TEXTURE_RECTANGLE, GL_TEXTURE_WRAP_S, GL_CLAMP_TO_EDGE);
  glTexParameteri(GL_TEXTURE_RECTANGLE, GL_TEXTURE_WRAP_T, GL_CLAMP_TO_EDGE);

  const CGLError cgl_err = CGLTexImageIOSurface2D(
      cgl_ctx_, GL_TEXTURE_RECTANGLE, GL_RGBA, static_cast<GLsizei>(width),
      static_cast<GLsizei>(height), GL_BGRA, GL_UNSIGNED_INT_8_8_8_8_REV,
      surface, 0);
  glBindTexture(GL_TEXTURE_RECTANGLE, 0);
  if (cgl_err != kCGLNoError) {
    glDeleteTextures(1, &tex_rect);
    CVPixelBufferRelease(pixel_buffer);
    if (error_out != nullptr) {
      *error_out = FormatCglError("CGLTexImageIOSurface2D failed", cgl_err);
    }
    return false;
  }

  GLuint fbo = 0;
  glGenFramebuffers(1, &fbo);
  if (fbo == 0) {
    glDeleteTextures(1, &tex_rect);
    CVPixelBufferRelease(pixel_buffer);
    if (error_out != nullptr) {
      *error_out = "glGenFramebuffers failed for IOSurface slot";
    }
    return false;
  }

  glBindFramebuffer(GL_FRAMEBUFFER, fbo);
  glFramebufferTexture2D(GL_FRAMEBUFFER, GL_COLOR_ATTACHMENT0,
                         GL_TEXTURE_RECTANGLE, tex_rect, 0);
  const GLenum fb_status = glCheckFramebufferStatus(GL_FRAMEBUFFER);
  glBindFramebuffer(GL_FRAMEBUFFER, 0);

  if (fb_status != GL_FRAMEBUFFER_COMPLETE) {
    glDeleteFramebuffers(1, &fbo);
    glDeleteTextures(1, &tex_rect);
    CVPixelBufferRelease(pixel_buffer);
    if (error_out != nullptr) {
      char buf[128] = {};
      std::snprintf(buf, sizeof(buf),
                    "IOSurface FBO incomplete (status 0x%04X)",
                    static_cast<unsigned int>(fb_status));
      *error_out = buf;
    }
    return false;
  }

  auto slot = std::make_unique<SurfaceSlot>();
  slot->pixel_buffer = pixel_buffer;
  slot->tex_rect = tex_rect;
  slot->fbo = fbo;
  slot->width = width;
  slot->height = height;
  *out_slot = std::move(slot);
  return true;
}

void RuneGlTextureMacos::DestroySurfaceSlotOnRenderThread(
    std::unique_ptr<SurfaceSlot>& slot) {
  if (slot == nullptr) {
    return;
  }
  if (cgl_ctx_ != nullptr) {
    if (slot->fbo != 0) {
      glDeleteFramebuffers(1, &slot->fbo);
      slot->fbo = 0;
    }
    if (slot->tex_rect != 0) {
      glDeleteTextures(1, &slot->tex_rect);
      slot->tex_rect = 0;
    }
  }
  if (slot->pixel_buffer != nullptr) {
    CVPixelBufferRelease(slot->pixel_buffer);
    slot->pixel_buffer = nullptr;
  }
  slot.reset();
}

bool RuneGlTextureMacos::InitializeOnRenderThread(CreateError* error_out) {
  if (!LoadHubSymbols(error_out)) {
    return false;
  }

  if (!CreateCglContext(error_out)) {
    return false;
  }

  std::unique_ptr<SurfaceSlot> initial_slot;
  std::string slot_err;
  if (!CreateSurfaceSlot(desired_width_, desired_height_, &initial_slot,
                         &slot_err)) {
    if (error_out != nullptr) {
      error_out->code = "SURFACE_CREATE_FAILED";
      error_out->message = slot_err;
    }
    return false;
  }

  const char* shader_dir =
      options_.shader_dir.empty() ? nullptr : options_.shader_dir.c_str();
  const char* asset_dir =
      options_.asset_dir.empty() ? nullptr : options_.asset_dir.c_str();
  const char* cache_dir =
      options_.cache_dir.empty() ? nullptr : options_.cache_dir.c_str();

  rust_renderer_ = hub_.create(shader_dir, asset_dir, cache_dir);
  if (rust_renderer_ == nullptr) {
    DestroySurfaceSlotOnRenderThread(initial_slot);
    if (error_out != nullptr) {
      error_out->code = "CREATE_FAILED";
      error_out->message = "rune_gl_create returned null";
    }
    return false;
  }

  if (!options_.scene_id.empty()) {
    const int32_t rc = hub_.set_scene(rust_renderer_, options_.scene_id.c_str());
    if (rc != 0) {
      hub_.destroy(rust_renderer_, &ResolveGlProcAddr);
      rust_renderer_ = nullptr;
      DestroySurfaceSlotOnRenderThread(initial_slot);
      if (error_out != nullptr) {
        error_out->code = "SET_SCENE_FAILED";
        error_out->message =
            "rune_gl_set_scene failed for '" + options_.scene_id + "'";
      }
      return false;
    }
  }

  {
    std::lock_guard<std::mutex> lock(front_mutex_);
    slots_[0] = std::move(initial_slot);
    slots_[1].reset();
    front_index_ = 0;
    has_rendered_frame_ = false;
  }

  return true;
}

void RuneGlTextureMacos::ShutdownOnRenderThread() {
  if (cgl_ctx_ != nullptr) {
    CGLSetCurrentContext(cgl_ctx_);
  }

  // Destroy Rust GL resources while the CGL context is still current.
  if (rust_renderer_ != nullptr && hub_.destroy != nullptr) {
    hub_.destroy(rust_renderer_,
                 cgl_ctx_ != nullptr ? &ResolveGlProcAddr : nullptr);
    rust_renderer_ = nullptr;
  }

  std::unique_ptr<SurfaceSlot> owned_slots[2];
  {
    std::lock_guard<std::mutex> lock(front_mutex_);
    front_disposed_ = true;
    has_rendered_frame_ = false;
    frame_available_cb_ = nullptr;
    owned_slots[0] = std::move(slots_[0]);
    owned_slots[1] = std::move(slots_[1]);
  }

  DestroySurfaceSlotOnRenderThread(owned_slots[0]);
  DestroySurfaceSlotOnRenderThread(owned_slots[1]);

  if (cgl_ctx_ != nullptr) {
    CGLSetCurrentContext(nullptr);
    CGLDestroyContext(cgl_ctx_);
    cgl_ctx_ = nullptr;
  }

  UnloadHubSymbols();
}

void RuneGlTextureMacos::RenderThreadMain() {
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

  uint64_t render_error_count = 0;

  for (;;) {
    uint32_t target_w = 0;
    uint32_t target_h = 0;
    std::string scene_to_set;
    bool apply_scene = false;
    bool run_warmup_begin = false;
    uint32_t warmup_tier = 2;
    bool run_warmup_step = false;

    {
      std::unique_lock<std::mutex> lock(mutex_);
      cv_.wait(lock, [this]() {
        return stopping_ || frame_requested_ || resize_pending_ ||
               has_pending_scene_ || warmup_begin_pending_ || warmup_active_;
      });

      if (stopping_) {
        break;
      }

      frame_requested_ = false;
      resize_pending_ = false;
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
    }

    if (apply_scene && rust_renderer_ != nullptr && hub_.set_scene != nullptr) {
      hub_.set_scene(rust_renderer_, scene_to_set.c_str());
    }

    if (run_warmup_step && rust_renderer_ != nullptr) {
      WarmupProgress progress{};
      if (run_warmup_begin && hub_.warmup_begin != nullptr) {
        hub_.warmup_begin(rust_renderer_, warmup_tier, &progress);
      }
      if (hub_.warmup_step != nullptr) {
        const int32_t step_rc =
            hub_.warmup_step(rust_renderer_, &ResolveGlProcAddr, &progress);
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
    }

    int back_index = 0;
    bool needs_recreate = false;
    {
      std::lock_guard<std::mutex> lock(front_mutex_);
      back_index = has_rendered_frame_ ? (1 - front_index_) : 0;
      const auto& current_back = slots_[back_index];
      needs_recreate = (current_back == nullptr ||
                        current_back->pixel_buffer == nullptr ||
                        current_back->width != target_w ||
                        current_back->height != target_h);
    }

    if (needs_recreate) {
      std::unique_ptr<SurfaceSlot> new_slot;
      std::string slot_err;
      if (!CreateSurfaceSlot(target_w, target_h, &new_slot, &slot_err)) {
        std::fprintf(stderr,
                     "[RuneGlTextureMacos] Failed to create %ux%u surface "
                     "slot: %s\n",
                     target_w, target_h, slot_err.c_str());
        continue;
      }

      std::unique_ptr<SurfaceSlot> old_slot;
      {
        std::lock_guard<std::mutex> lock(front_mutex_);
        old_slot = std::move(slots_[back_index]);
        slots_[back_index] = std::move(new_slot);
      }
      // Safe to destroy immediately outside front_mutex_: CopyPixelBuffer
      // retains its own CVPixelBufferRef under front_mutex_ before returning.
      DestroySurfaceSlotOnRenderThread(old_slot);
    }

    GLuint back_fbo = 0;
    uint32_t back_w = 0;
    uint32_t back_h = 0;
    {
      std::lock_guard<std::mutex> lock(front_mutex_);
      const auto& slot = slots_[back_index];
      if (slot != nullptr) {
        back_fbo = slot->fbo;
        back_w = slot->width;
        back_h = slot->height;
      }
    }

    if (back_fbo == 0 || rust_renderer_ == nullptr) {
      continue;
    }

    // Y-orientation proof (flags = 0 -> uFlipYHeight = 0.0):
    // 1. In growth_view_body.glsl, uv.y = FlutterFragCoord().y / uSize.y and
    //    pxP.y = 0.5 - uv.y, so uv.y = 0.0 (gl_FragCoord.y = 0.5) renders the
    //    TOP of the 3D scene (sky).
    // 2. All intermediate FBOs store scene top at row 0 (v = 0.0). With
    //    uFlipYHeight = 0.0, composite.frag samples uScene at uv.y = 0.0 for
    //    gl_FragCoord.y = 0.5 and writes scene top to row 0 of back_fbo.
    // 3. CGLTexImageIOSurface2D maps OpenGL row 0 (gl_FragCoord.y = 0.5) to
    //    memory offset 0 (row 0) of the IOSurface backing store, which CoreVideo
    //    and Metal (FlutterMacOS FlutterTexture) display at the TOP of the
    //    widget. Therefore no Y-flip is required (flags = 0).
    const int32_t rc = hub_.render_to_fbo(rust_renderer_, back_fbo, back_w,
                                          back_h, kSurfaceFlagNone,
                                          &ResolveGlProcAddr);
    // rc == 1: frame presented; rc == 0: T0 AB-frame Phase A deferred (skip
    // flush/present); rc < 0: render error.
    if (rc < 0) {
      ++render_error_count;
      if (render_error_count <= 5u || (render_error_count % 60u) == 0u) {
        std::fprintf(
            stderr,
            "[RuneGlTextureMacos] rune_gl_render_to_fbo failed (rc=%d, "
            "count=%llu)\n",
            rc, static_cast<unsigned long long>(render_error_count));
      }
      continue;
    }
    if (rc != 1) {
      continue;
    }

    // Synchronize OpenGL commands before Flutter's Metal compositor samples
    // the shared IOSurface backing store.
    constexpr GLuint64 kSyncTimeoutNs = 1000000000ull;
    bool synced = false;
    GLsync sync = glFenceSync(GL_SYNC_GPU_COMMANDS_COMPLETE, 0);
    if (sync != nullptr) {
      const GLenum wait_res =
          glClientWaitSync(sync, GL_SYNC_FLUSH_COMMANDS_BIT, kSyncTimeoutNs);
      glDeleteSync(sync);
      synced = (wait_res == GL_ALREADY_SIGNALED ||
                wait_res == GL_CONDITION_SATISFIED);
    }
    if (!synced) {
      glFinish();
    }

    FrameAvailableCallback notify_cb;
    {
      std::lock_guard<std::mutex> lock(front_mutex_);
      if (!front_disposed_ && slots_[back_index] != nullptr &&
          slots_[back_index]->fbo == back_fbo) {
        front_index_ = back_index;
        has_rendered_frame_ = true;
        notify_cb = frame_available_cb_;
      }
    }

    if (notify_cb) {
      notify_cb();
    }
  }

  ShutdownOnRenderThread();
}

}  // namespace rune_gl
