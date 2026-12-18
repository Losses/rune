#include "RuneGlTextureIos.h"

#import <Foundation/Foundation.h>
#import <OpenGLES/ES3/glext.h>

#include <CoreFoundation/CoreFoundation.h>
#include <dlfcn.h>

#include <cstdio>
#include <cstring>
#include <utility>

#ifndef GL_BGRA_EXT
#define GL_BGRA_EXT 0x80E1
#endif

namespace rune_gl {

namespace {

constexpr uint32_t kSurfaceFlagNone = 0u;

// Upper bound for the render thread's wait on one frame's GPU work before it
// hands the frame to Flutter.
constexpr GLuint64 kFrameFenceTimeoutNs = 1000000000ull;

uint32_t ClampDimension(uint32_t value) {
  if (value < 2u) {
    return 2u;
  }
  if (value > 8192u) {
    return 8192u;
  }
  return value & ~1u;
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

void* GetOpenGlesFrameworkHandle() {
  static void* handle = []() -> void* {
    return dlopen("/System/Library/Frameworks/OpenGLES.framework/OpenGLES",
                  RTLD_LAZY | RTLD_LOCAL);
  }();
  return handle;
}

}  // namespace

RuneGlTextureIos::RuneGlTextureIos(CreateOptions options)
    : options_(std::move(options)),
      desired_width_(ClampDimension(options_.width)),
      desired_height_(ClampDimension(options_.height)) {}

RuneGlTextureIos::~RuneGlTextureIos() {
  Dispose();
}

std::shared_ptr<RuneGlTextureIos> RuneGlTextureIos::Create(
    const CreateOptions& options,
    CreateError* error_out) {
  auto instance =
      std::shared_ptr<RuneGlTextureIos>(new RuneGlTextureIos(options));
  if (!instance->StartAndWaitForInit(error_out)) {
    return nullptr;
  }
  return instance;
}

bool RuneGlTextureIos::StartAndWaitForInit(CreateError* error_out) {
  render_thread_ = std::thread(&RuneGlTextureIos::RenderThreadMain, this);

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

void RuneGlTextureIos::SetFrameAvailableCallback(
    FrameAvailableCallback callback) {
  std::lock_guard<std::mutex> lock(front_mutex_);
  frame_available_cb_ = std::move(callback);
}

void RuneGlTextureIos::Resize(uint32_t width, uint32_t height) {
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
    cv_.notify_all();
  }
}

bool RuneGlTextureIos::SetScene(const std::string& scene_id,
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
        *error_out = "RuneGlTextureIos is disposed";
      }
      return false;
    }
    pending_scene_id_ = scene_id;
    has_pending_scene_ = true;
    frame_requested_ = true;
  }
  cv_.notify_all();
  return true;
}

void RuneGlTextureIos::RequestFrame() {
  {
    std::lock_guard<std::mutex> lock(mutex_);
    if (stopping_ || disposed_) {
      return;
    }
    frame_requested_ = true;
  }
  cv_.notify_all();
}

bool RuneGlTextureIos::StartWarmup(uint32_t tier,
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
#if TARGET_OS_SIMULATOR
  {
    std::lock_guard<std::mutex> lock(mutex_);
    if (stopping_ || disposed_) {
      if (error_out != nullptr) {
        *error_out = "RuneGlTextureIos is disposed";
      }
      return false;
    }
    warmup_active_ = false;
    warmup_begin_pending_ = false;
    warmup_has_progress_ = true;
    warmup_progress_ = WarmupProgress{0, 0, 1.0f, 0.0f, -1, 1};
    snapshot = warmup_progress_;
    active = false;
  }
  static dispatch_once_t warmup_skip_log_once;
  dispatch_once(&warmup_skip_log_once, ^{
    NSLog(@"[RuneGlTextureIos] Skipping full 9-scene shader warmup on iOS "
          @"Simulator software GLRendererFloat compiler");
  });
#else
  {
    std::lock_guard<std::mutex> lock(mutex_);
    if (stopping_ || disposed_) {
      if (error_out != nullptr) {
        *error_out = "RuneGlTextureIos is disposed";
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
#endif
  if (active) {
    cv_.notify_all();
  }
  if (out_progress != nullptr) {
    *out_progress = snapshot;
  }
  if (out_active != nullptr) {
    *out_active = active;
  }
  return true;
}

bool RuneGlTextureIos::GetWarmupProgress(WarmupProgress* out_progress,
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

void RuneGlTextureIos::Suspend() {
  std::unique_lock<std::mutex> lock(mutex_);
  if (stopping_ || disposed_ || suspend_requested_) {
    return;
  }
  suspend_requested_ = true;
  suspend_acked_ = false;
  cv_.notify_all();
  // No timeout: returning before the render thread has drained its GL work
  // would let that work run after the app enters the background. The wait is
  // bounded by one frame plus a glFinish.
  cv_.wait(lock, [this]() { return suspend_acked_ || stopping_; });
}

void RuneGlTextureIos::Resume() {
  {
    std::lock_guard<std::mutex> lock(mutex_);
    if (!suspend_requested_) {
      return;
    }
    suspend_requested_ = false;
    suspend_acked_ = false;
    // Redraw once so the texture is current after returning to foreground.
    frame_requested_ = true;
  }
  cv_.notify_all();
}

void RuneGlTextureIos::Dispose() {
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

CVPixelBufferRef RuneGlTextureIos::CopyPixelBuffer() {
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

const void* RuneGlTextureIos::ResolveGlProcAddr(const char* name) {
  if (name == nullptr) {
    return nullptr;
  }
  void* gl_handle = GetOpenGlesFrameworkHandle();
  if (gl_handle != nullptr) {
    void* sym = dlsym(gl_handle, name);
    if (sym != nullptr) {
      return sym;
    }
  }
  return dlsym(RTLD_DEFAULT, name);
}

bool RuneGlTextureIos::LoadHubSymbols(CreateError* error_out) {
  HubSymbols syms{};

  // The Rust hub is linked into the app as a static library or an embedded
  // framework that is already loaded, so the process-wide lookup normally
  // succeeds.
  if (ResolveAllHubSymbols(RTLD_DEFAULT, &syms.create, &syms.destroy,
                           &syms.set_scene, &syms.render_to_fbo)) {
    ResolveSymbol(RTLD_DEFAULT, "rune_gl_warmup_begin", &syms.warmup_begin);
    ResolveSymbol(RTLD_DEFAULT, "rune_gl_warmup_step", &syms.warmup_step);
    ResolveSymbol(RTLD_DEFAULT, "rune_gl_warmup_get_progress",
                  &syms.warmup_get_progress);
    hub_ = syms;
    return true;
  }

  static constexpr const char* kCandidatePaths[] = {
      "@rpath/hub.framework/hub",
      "@rpath/libhub.framework/libhub",
      "@rpath/rinf.framework/rinf",
      "@executable_path/Frameworks/hub.framework/hub",
      "@executable_path/Frameworks/rinf.framework/rinf",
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
        "Could not resolve required rune_gl_* FFI symbols from the process";
  }
  return false;
}

void RuneGlTextureIos::UnloadHubSymbols() {
  if (hub_.owns_handle && hub_.handle != nullptr) {
    dlclose(hub_.handle);
  }
  hub_ = HubSymbols{};
}

bool RuneGlTextureIos::CreateEaglContext(CreateError* error_out) {
  eagl_ctx_ = [[EAGLContext alloc] initWithAPI:kEAGLRenderingAPIOpenGLES3];
  if (eagl_ctx_ == nil) {
    if (error_out != nullptr) {
      error_out->code = "EAGL_CONTEXT_FAILED";
      error_out->message = "Failed to create an OpenGL ES 3.0 EAGLContext";
    }
    return false;
  }

  if (![EAGLContext setCurrentContext:eagl_ctx_]) {
    eagl_ctx_ = nil;
    if (error_out != nullptr) {
      error_out->code = "EAGL_MAKE_CURRENT_FAILED";
      error_out->message = "EAGLContext setCurrentContext failed";
    }
    return false;
  }

  const CVReturn status = CVOpenGLESTextureCacheCreate(
      kCFAllocatorDefault, nullptr, eagl_ctx_, nullptr, &texture_cache_);
  if (status != kCVReturnSuccess || texture_cache_ == nullptr) {
    texture_cache_ = nullptr;
#if TARGET_OS_SIMULATOR
    NSLog(@"[RuneGlTextureIos] CVOpenGLESTextureCacheCreate failed on "
          @"Simulator (CVReturn %d); will use glReadPixels fallback",
          static_cast<int>(status));
#else
    [EAGLContext setCurrentContext:nil];
    eagl_ctx_ = nil;
    if (error_out != nullptr) {
      error_out->code = "TEXTURE_CACHE_FAILED";
      error_out->message =
          FormatCvError("CVOpenGLESTextureCacheCreate failed", status);
    }
    return false;
#endif
  }

  return true;
}

bool RuneGlTextureIos::CreateSurfaceSlot(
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
      kCVPixelBufferOpenGLESCompatibilityKey,
  };
  const void* values[3] = {
      empty_io_props,
      kCFBooleanTrue,
      kCFBooleanTrue,
  };
  CFDictionaryRef attrs = CFDictionaryCreate(
      kCFAllocatorDefault, keys, values, 3, &kCFTypeDictionaryKeyCallBacks,
      &kCFTypeDictionaryValueCallBacks);
  CFRelease(empty_io_props);
  if (attrs == nullptr) {
    if (error_out != nullptr) {
      *error_out = "CFDictionaryCreate failed for pixel buffer attributes";
    }
    return false;
  }

  CVPixelBufferRef pixel_buffer = nullptr;
  CVReturn cv_status =
      CVPixelBufferCreate(kCFAllocatorDefault, width, height,
                          kCVPixelFormatType_32BGRA, attrs, &pixel_buffer);
  CFRelease(attrs);
  if (cv_status != kCVReturnSuccess || pixel_buffer == nullptr) {
    if (error_out != nullptr) {
      *error_out = FormatCvError("CVPixelBufferCreate failed", cv_status);
    }
    return false;
  }

  CVOpenGLESTextureRef cv_texture = nullptr;
  GLuint fbo = 0;
  std::string zero_copy_err;

  if (texture_cache_ != nullptr) {
    cv_status = CVOpenGLESTextureCacheCreateTextureFromImage(
        kCFAllocatorDefault, texture_cache_, pixel_buffer, nullptr,
        GL_TEXTURE_2D, GL_RGBA, static_cast<GLsizei>(width),
        static_cast<GLsizei>(height), GL_BGRA_EXT, GL_UNSIGNED_BYTE, 0,
        &cv_texture);
    if (cv_status != kCVReturnSuccess || cv_texture == nullptr) {
      zero_copy_err = FormatCvError(
          "CVOpenGLESTextureCacheCreateTextureFromImage failed", cv_status);
      cv_texture = nullptr;
    } else {
      const GLenum target = CVOpenGLESTextureGetTarget(cv_texture);
      const GLuint tex = CVOpenGLESTextureGetName(cv_texture);
      glBindTexture(target, tex);
      glTexParameteri(target, GL_TEXTURE_MIN_FILTER, GL_LINEAR);
      glTexParameteri(target, GL_TEXTURE_MAG_FILTER, GL_LINEAR);
      glTexParameteri(target, GL_TEXTURE_WRAP_S, GL_CLAMP_TO_EDGE);
      glTexParameteri(target, GL_TEXTURE_WRAP_T, GL_CLAMP_TO_EDGE);
      glBindTexture(target, 0);

      glGenFramebuffers(1, &fbo);
      if (fbo == 0) {
        zero_copy_err = "glGenFramebuffers failed for IOSurface slot";
        CFRelease(cv_texture);
        cv_texture = nullptr;
      } else {
        glBindFramebuffer(GL_FRAMEBUFFER, fbo);
        glFramebufferTexture2D(GL_FRAMEBUFFER, GL_COLOR_ATTACHMENT0, target,
                               tex, 0);
        const GLenum fb_status = glCheckFramebufferStatus(GL_FRAMEBUFFER);
        glBindFramebuffer(GL_FRAMEBUFFER, 0);

        if (fb_status != GL_FRAMEBUFFER_COMPLETE) {
          glDeleteFramebuffers(1, &fbo);
          fbo = 0;
          CFRelease(cv_texture);
          cv_texture = nullptr;
          char buf[128] = {};
          std::snprintf(buf, sizeof(buf),
                        "IOSurface FBO incomplete (status 0x%04X)",
                        static_cast<unsigned int>(fb_status));
          zero_copy_err = buf;
        }
      }
    }
  } else {
    zero_copy_err = "CVOpenGLESTextureCacheRef is unavailable";
  }

  if (fbo != 0 && cv_texture != nullptr) {
    auto slot = std::make_unique<SurfaceSlot>();
    slot->pixel_buffer = pixel_buffer;
    slot->cv_texture = cv_texture;
    slot->fbo = fbo;
    slot->width = width;
    slot->height = height;
    *out_slot = std::move(slot);
    return true;
  }

#if TARGET_OS_SIMULATOR
  NSLog(@"[RuneGlTextureIos] Simulator zero-copy IOSurface FBO failed "
        @"(%s); falling back to GL_TEXTURE_2D + glReadPixels",
        zero_copy_err.c_str());

  GLuint fallback_tex = 0;
  glGenTextures(1, &fallback_tex);
  if (fallback_tex == 0) {
    CVPixelBufferRelease(pixel_buffer);
    if (error_out != nullptr) {
      *error_out = "glGenTextures failed for Simulator fallback slot";
    }
    return false;
  }

  glBindTexture(GL_TEXTURE_2D, fallback_tex);
  glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_LINEAR);
  glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_LINEAR);
  glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_S, GL_CLAMP_TO_EDGE);
  glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_T, GL_CLAMP_TO_EDGE);
  glTexImage2D(GL_TEXTURE_2D, 0, GL_RGBA, static_cast<GLsizei>(width),
               static_cast<GLsizei>(height), 0, GL_RGBA, GL_UNSIGNED_BYTE,
               nullptr);
  glBindTexture(GL_TEXTURE_2D, 0);

  glGenFramebuffers(1, &fbo);
  if (fbo == 0) {
    glDeleteTextures(1, &fallback_tex);
    CVPixelBufferRelease(pixel_buffer);
    if (error_out != nullptr) {
      *error_out = "glGenFramebuffers failed for Simulator fallback slot";
    }
    return false;
  }

  glBindFramebuffer(GL_FRAMEBUFFER, fbo);
  glFramebufferTexture2D(GL_FRAMEBUFFER, GL_COLOR_ATTACHMENT0, GL_TEXTURE_2D,
                         fallback_tex, 0);
  const GLenum fallback_status = glCheckFramebufferStatus(GL_FRAMEBUFFER);
  glBindFramebuffer(GL_FRAMEBUFFER, 0);

  if (fallback_status != GL_FRAMEBUFFER_COMPLETE) {
    glDeleteFramebuffers(1, &fbo);
    glDeleteTextures(1, &fallback_tex);
    CVPixelBufferRelease(pixel_buffer);
    if (error_out != nullptr) {
      char buf[128] = {};
      std::snprintf(buf, sizeof(buf),
                    "Simulator fallback FBO incomplete (status 0x%04X)",
                    static_cast<unsigned int>(fallback_status));
      *error_out = buf;
    }
    return false;
  }

  auto slot = std::make_unique<SurfaceSlot>();
  slot->pixel_buffer = pixel_buffer;
  slot->cv_texture = nullptr;
  slot->fbo = fbo;
  slot->fallback_texture = fallback_tex;
  slot->uses_readback = true;
  slot->width = width;
  slot->height = height;
  *out_slot = std::move(slot);
  return true;
#else
  CVPixelBufferRelease(pixel_buffer);
  if (error_out != nullptr) {
    *error_out = zero_copy_err;
  }
  return false;
#endif
}

void RuneGlTextureIos::DestroySurfaceSlotOnRenderThread(
    std::unique_ptr<SurfaceSlot>& slot,
    bool gl_allowed) {
  if (slot == nullptr) {
    return;
  }
  if (gl_allowed && eagl_ctx_ != nil && slot->fbo != 0) {
    glDeleteFramebuffers(1, &slot->fbo);
    slot->fbo = 0;
  }
#if TARGET_OS_SIMULATOR
  if (gl_allowed && eagl_ctx_ != nil && slot->fallback_texture != 0) {
    glDeleteTextures(1, &slot->fallback_texture);
    slot->fallback_texture = 0;
  }
#endif
  if (slot->cv_texture != nullptr) {
    CFRelease(slot->cv_texture);
    slot->cv_texture = nullptr;
  }
  if (slot->pixel_buffer != nullptr) {
    CVPixelBufferRelease(slot->pixel_buffer);
    slot->pixel_buffer = nullptr;
  }
  if (gl_allowed && texture_cache_ != nullptr) {
    CVOpenGLESTextureCacheFlush(texture_cache_, 0);
  }
  slot.reset();
}

#if TARGET_OS_SIMULATOR
bool RuneGlTextureIos::ReadbackSlotToPixelBuffer(SurfaceSlot* slot) {
  if (slot == nullptr || slot->fbo == 0 || slot->pixel_buffer == nullptr ||
      slot->width == 0 || slot->height == 0) {
    return false;
  }

  const CVReturn lock_status =
      CVPixelBufferLockBaseAddress(slot->pixel_buffer, 0);
  if (lock_status != kCVReturnSuccess) {
    NSLog(@"[RuneGlTextureIos] CVPixelBufferLockBaseAddress failed "
          @"(CVReturn %d)",
          static_cast<int>(lock_status));
    return false;
  }

  uint8_t* dst =
      static_cast<uint8_t*>(CVPixelBufferGetBaseAddress(slot->pixel_buffer));
  const size_t bytes_per_row = CVPixelBufferGetBytesPerRow(slot->pixel_buffer);
  const size_t tight_row_bytes = static_cast<size_t>(slot->width) * 4u;
  if (dst == nullptr || bytes_per_row < tight_row_bytes) {
    CVPixelBufferUnlockBaseAddress(slot->pixel_buffer, 0);
    return false;
  }

  const size_t total_bytes = tight_row_bytes * static_cast<size_t>(slot->height);
  if (readback_buffer_.size() < total_bytes) {
    readback_buffer_.resize(total_bytes);
  }

  glBindFramebuffer(GL_FRAMEBUFFER, slot->fbo);
  glPixelStorei(GL_PACK_ALIGNMENT, 1);
  glPixelStorei(GL_PACK_ROW_LENGTH, 0);
  while (glGetError() != GL_NO_ERROR) {
  }

  bool read_bgra = false;
  if (readback_bgra_supported_) {
    glReadPixels(0, 0, static_cast<GLsizei>(slot->width),
                 static_cast<GLsizei>(slot->height), GL_BGRA_EXT,
                 GL_UNSIGNED_BYTE, readback_buffer_.data());
    if (glGetError() == GL_NO_ERROR) {
      read_bgra = true;
    } else {
      readback_bgra_supported_ = false;
      while (glGetError() != GL_NO_ERROR) {
      }
    }
  }

  if (read_bgra) {
    for (uint32_t y = 0; y < slot->height; ++y) {
      const uint8_t* src_row =
          readback_buffer_.data() + static_cast<size_t>(y) * tight_row_bytes;
      uint8_t* dst_row = dst + static_cast<size_t>(y) * bytes_per_row;
      std::memcpy(dst_row, src_row, tight_row_bytes);
    }
  } else {
    glReadPixels(0, 0, static_cast<GLsizei>(slot->width),
                 static_cast<GLsizei>(slot->height), GL_RGBA, GL_UNSIGNED_BYTE,
                 readback_buffer_.data());
    const GLenum err = glGetError();
    if (err != GL_NO_ERROR) {
      glBindFramebuffer(GL_FRAMEBUFFER, 0);
      CVPixelBufferUnlockBaseAddress(slot->pixel_buffer, 0);
      NSLog(@"[RuneGlTextureIos] Simulator glReadPixels(GL_RGBA) failed "
            @"(glError=0x%04X)",
            static_cast<unsigned int>(err));
      return false;
    }
    for (uint32_t y = 0; y < slot->height; ++y) {
      const uint8_t* src_row =
          readback_buffer_.data() + static_cast<size_t>(y) * tight_row_bytes;
      uint8_t* dst_row = dst + static_cast<size_t>(y) * bytes_per_row;
      for (uint32_t x = 0; x < slot->width; ++x) {
        const size_t px = static_cast<size_t>(x) * 4u;
        dst_row[px + 0] = src_row[px + 2];
        dst_row[px + 1] = src_row[px + 1];
        dst_row[px + 2] = src_row[px + 0];
        dst_row[px + 3] = src_row[px + 3];
      }
    }
  }

  glBindFramebuffer(GL_FRAMEBUFFER, 0);
  CVPixelBufferUnlockBaseAddress(slot->pixel_buffer, 0);
  static dispatch_once_t readback_log_once;
  dispatch_once(&readback_log_once, ^{
    NSLog(@"[RuneGlTextureIos] ReadbackSlotToPixelBuffer active (%ux%u, "
          @"format=%s)",
          slot->width, slot->height, read_bgra ? "GL_BGRA_EXT" : "GL_RGBA");
  });
  return true;
}
#endif

bool RuneGlTextureIos::InitializeOnRenderThread(CreateError* error_out) {
  if (!LoadHubSymbols(error_out)) {
    return false;
  }

  if (!CreateEaglContext(error_out)) {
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
    DestroySurfaceSlotOnRenderThread(initial_slot, true);
    if (error_out != nullptr) {
      error_out->code = "CREATE_FAILED";
      error_out->message = "rune_gl_create returned null";
    }
    return false;
  }

  if (!options_.scene_id.empty()) {
    const int32_t rc =
        hub_.set_scene(rust_renderer_, options_.scene_id.c_str());
    if (rc != 0) {
      hub_.destroy(rust_renderer_, &ResolveGlProcAddr);
      rust_renderer_ = nullptr;
      DestroySurfaceSlotOnRenderThread(initial_slot, true);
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

void RuneGlTextureIos::ShutdownOnRenderThread(bool gl_allowed) {
  // While suspended the app may be in the background, where any GL command
  // can get it killed. Then only memory is released: GL objects go away with
  // the context, and rune_gl_destroy without a loader issues no GL calls.
  const bool use_gl = gl_allowed && eagl_ctx_ != nil;
  if (use_gl) {
    [EAGLContext setCurrentContext:eagl_ctx_];
  }

  // Destroy Rust GL resources while the EAGL context is still current.
  if (rust_renderer_ != nullptr && hub_.destroy != nullptr) {
    hub_.destroy(rust_renderer_, use_gl ? &ResolveGlProcAddr : nullptr);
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

  DestroySurfaceSlotOnRenderThread(owned_slots[0], use_gl);
  DestroySurfaceSlotOnRenderThread(owned_slots[1], use_gl);

  if (texture_cache_ != nullptr) {
    CFRelease(texture_cache_);
    texture_cache_ = nullptr;
  }

  if (eagl_ctx_ != nil) {
    if (use_gl) {
      glFinish();
    }
    [EAGLContext setCurrentContext:nil];
    eagl_ctx_ = nil;
  }

  UnloadHubSymbols();
}

void RuneGlTextureIos::RenderThreadMain() {
  @autoreleasepool {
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
      ShutdownOnRenderThread(true);
      return;
    }
  }

  uint64_t render_failure_count = 0;

  for (;;) {
    @autoreleasepool {
      uint32_t target_w = 0;
      uint32_t target_h = 0;
      std::string scene_to_set;
      bool apply_scene = false;
      bool ack_suspend = false;
      bool run_warmup_begin = false;
      uint32_t warmup_tier = 2;
      bool run_warmup_step = false;

      {
        std::unique_lock<std::mutex> lock(mutex_);
        cv_.wait(lock, [this]() {
          if (stopping_) {
            return true;
          }
          if (suspend_requested_) {
            return !suspend_acked_;
          }
          return frame_requested_ || resize_pending_ || has_pending_scene_ ||
                 warmup_begin_pending_ || warmup_active_;
        });

        if (stopping_) {
          break;
        }

        if (suspend_requested_) {
          ack_suspend = true;
        } else {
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
      }

      if (ack_suspend) {
        // Drain all submitted GL work before the app leaves the foreground.
        glFinish();
        {
          std::lock_guard<std::mutex> lock(mutex_);
          suspend_acked_ = true;
        }
        cv_.notify_all();
        continue;
      }

      if (apply_scene && rust_renderer_ != nullptr &&
          hub_.set_scene != nullptr) {
        hub_.set_scene(rust_renderer_, scene_to_set.c_str());
      }

      if (run_warmup_step) {
        const bool context_ready =
            eagl_ctx_ != nil &&
            ([EAGLContext currentContext] == eagl_ctx_ ||
             [EAGLContext setCurrentContext:eagl_ctx_]);
        WarmupProgress progress{};
        if (!context_ready || rust_renderer_ == nullptr) {
          NSLog(@"[RuneGlTextureIos] Aborting warmup: EAGL context or "
                @"renderer unavailable");
          progress.is_complete = 1;
          progress.progress = 1.0f;
          progress.eta_seconds = 0.0f;
          progress.current_scene_id = -1;
        } else {
          if (run_warmup_begin && hub_.warmup_begin != nullptr) {
            const int32_t begin_rc =
                hub_.warmup_begin(rust_renderer_, warmup_tier, &progress);
            if (begin_rc != 0) {
              NSLog(@"[RuneGlTextureIos] warmup_begin failed (rc=%d)",
                    begin_rc);
            }
          }
          if (hub_.warmup_step != nullptr) {
            const int32_t step_rc =
                hub_.warmup_step(rust_renderer_, &ResolveGlProcAddr, &progress);
            if (step_rc != 0) {
              NSLog(@"[RuneGlTextureIos] warmup_step failed (rc=%d, "
                    @"glError=0x%04X)",
                    step_rc, static_cast<unsigned int>(glGetError()));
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
          NSLog(@"[RuneGlTextureIos] Failed to create %ux%u surface "
                @"slot: %s",
                target_w, target_h, slot_err.c_str());
          continue;
        }

        std::unique_ptr<SurfaceSlot> old_slot;
        {
          std::lock_guard<std::mutex> lock(front_mutex_);
          old_slot = std::move(slots_[back_index]);
          slots_[back_index] = std::move(new_slot);
        }
        // Safe to destroy outside front_mutex_: CopyPixelBuffer retains its
        // own CVPixelBufferRef under front_mutex_ before returning.
        DestroySurfaceSlotOnRenderThread(old_slot, true);
      }

      GLuint back_fbo = 0;
      uint32_t back_w = 0;
      uint32_t back_h = 0;
#if TARGET_OS_SIMULATOR
      SurfaceSlot* back_slot = nullptr;
      bool back_uses_readback = false;
#endif
      {
        std::lock_guard<std::mutex> lock(front_mutex_);
        const auto& slot = slots_[back_index];
        if (slot != nullptr) {
          back_fbo = slot->fbo;
          back_w = slot->width;
          back_h = slot->height;
#if TARGET_OS_SIMULATOR
          back_slot = slot.get();
          back_uses_readback = slot->uses_readback;
#endif
        }
      }

      if (back_fbo == 0 || rust_renderer_ == nullptr) {
        continue;
      }

      // As on macOS, GL row 0 lands in row 0 of the IOSurface backing store,
      // which Flutter displays at the top of the widget, so no Y flip.
      const int32_t rc =
          hub_.render_to_fbo(rust_renderer_, back_fbo, back_w, back_h,
                             kSurfaceFlagNone, &ResolveGlProcAddr);
      if (rc == 0) {
        // T0 AB-frame Phase A completed offscreen render and flushed; skip
        // fence/promotion until Phase B presents on the next VSync.
        continue;
      }
      if (rc != 1) {
        ++render_failure_count;
        const GLenum gl_err = glGetError();
        if (render_failure_count <= 5 || (render_failure_count % 120) == 0) {
          NSLog(@"[RuneGlTextureIos] render_to_fbo failed (rc=%d, "
                @"glError=0x%04X, count=%llu)",
                rc, static_cast<unsigned int>(gl_err),
                static_cast<unsigned long long>(render_failure_count));
        }
        continue;
      }

#if TARGET_OS_SIMULATOR
      if (back_uses_readback) {
        if (!ReadbackSlotToPixelBuffer(back_slot)) {
          continue;
        }
      } else
#endif
      {
        // Wait for this frame's GPU work before promoting the buffer, so
        // Flutter's Metal compositor never samples a half-written
        // CVPixelBuffer.
        GLsync fence = glFenceSync(GL_SYNC_GPU_COMMANDS_COMPLETE, 0);
        if (fence == nullptr) {
          glFinish();
        } else {
          const GLenum wait = glClientWaitSync(
              fence, GL_SYNC_FLUSH_COMMANDS_BIT, kFrameFenceTimeoutNs);
          glDeleteSync(fence);
          if (wait != GL_ALREADY_SIGNALED && wait != GL_CONDITION_SATISFIED) {
            NSLog(@"[RuneGlTextureIos] glClientWaitSync returned 0x%04X "
                  @"(glError=0x%04X); falling back to glFinish()",
                  static_cast<unsigned int>(wait),
                  static_cast<unsigned int>(glGetError()));
            glFinish();
          }
        }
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
  }

  bool gl_allowed = true;
  {
    std::lock_guard<std::mutex> lock(mutex_);
    gl_allowed = !suspend_requested_;
  }
  @autoreleasepool {
    ShutdownOnRenderThread(gl_allowed);
  }
}

}  // namespace rune_gl
