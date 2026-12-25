#include <EGL/egl.h>
#include <EGL/eglext.h>
#include <GLES3/gl3.h>
#include <android/log.h>
#include <android/native_window.h>
#include <android/native_window_jni.h>
#include <dlfcn.h>
#include <jni.h>

#include <atomic>
#include <chrono>
#include <condition_variable>
#include <cstdint>
#include <cstdlib>
#include <cstring>
#include <deque>
#include <mutex>
#include <string>
#include <thread>
#include <unordered_set>
#include <utility>
#include <vector>

#ifndef EGL_OPENGL_ES3_BIT
#define EGL_OPENGL_ES3_BIT 0x00000040
#endif

namespace rune_gl {

namespace {

constexpr const char* kLogTag = "RuneGlTextureAndroid";
constexpr uint32_t kSurfaceFlagFlipY = 1u;
constexpr auto kCoverWallFrameInterval = std::chrono::microseconds(33333);

std::atomic<JavaVM*> g_java_vm{nullptr};

// Attaches the calling native thread to the JVM once for its lifetime so any
// internal ART/framework/driver JNI calls on this thread reuse the attachment
// instead of repeatedly creating and destroying transient Thread-N entries.
class ScopedJniThreadAttach {
 public:
  explicit ScopedJniThreadAttach(const char* thread_name) {
    JavaVM* vm = g_java_vm.load(std::memory_order_acquire);
    if (vm == nullptr) {
      return;
    }
    JNIEnv* env = nullptr;
    const jint status =
        vm->GetEnv(reinterpret_cast<void**>(&env), JNI_VERSION_1_6);
    if (status == JNI_EDETACHED) {
      JavaVMAttachArgs args{};
      args.version = JNI_VERSION_1_6;
      args.name = const_cast<char*>(thread_name);
      args.group = nullptr;
      if (vm->AttachCurrentThread(&env, &args) == JNI_OK && env != nullptr) {
        vm_ = vm;
        env_ = env;
        attached_ = true;
      } else {
        __android_log_print(ANDROID_LOG_WARN, kLogTag,
                            "AttachCurrentThread failed for '%s'", thread_name);
      }
    } else if (status == JNI_OK) {
      vm_ = vm;
      env_ = env;
    }
  }

  ~ScopedJniThreadAttach() {
    if (attached_ && vm_ != nullptr) {
      vm_->DetachCurrentThread();
    }
  }

  ScopedJniThreadAttach(const ScopedJniThreadAttach&) = delete;
  ScopedJniThreadAttach& operator=(const ScopedJniThreadAttach&) = delete;

  JNIEnv* env() const { return env_; }

 private:
  JavaVM* vm_ = nullptr;
  JNIEnv* env_ = nullptr;
  bool attached_ = false;
};

bool IsCoverWallScene(const std::string& scene_id) {
  return scene_id == "cover_wall" || scene_id == "coverwall";
}

struct WarmupProgress {
  uint32_t completed_steps = 0;
  uint32_t total_steps = 0;
  float progress = 0.0f;
  float eta_seconds = -1.0f;
  int32_t current_scene_id = -1;
  uint8_t is_complete = 0;
};

struct CoverWallParams {
  float color_r = 0.28f;
  float color_g = 0.52f;
  float color_b = 0.90f;
  float color2_r = 0.05f;
  float color2_g = 0.12f;
  float color2_b = 0.25f;
  float shadow_r = 0.0f;
  float shadow_g = 0.0f;
  float shadow_b = 0.0f;
  float bg_r = 0.0f;
  float bg_g = 0.0f;
  float bg_b = 0.0f;
  float mult_x = 2.0f;
  float mult_y = 2.0f;
  float hue_deg = 180.0f;
  float brightness = 1.0f;
  float mouse_influence = -0.2f;
  float scale = 1.25f;
  float noise = 1.5f;
  float bw = 0.0f;
  float mouse_x = 0.0f;
  float mouse_y = 0.0f;
  float scrim_from = 20.0f / 255.0f;
  float scrim_to = 1.0f;
  float scrim_radius = 1.5f;
  float time_override = 0.0f;
  uint8_t has_time_override = 0;
  uint8_t is_dark = 1;
  uint8_t reserved[2] = {0, 0};
};

static_assert(sizeof(CoverWallParams) == 26 * 4 + 4,
              "CoverWallParams layout must match Rust RuneGlCoverWallParams");

using GetProcAddrFn = const void* (*)(const char*);
using RuneGlCreateFn = void* (*)(const char*, const char*, const char*);
using RuneGlDestroyFn = void (*)(void*, GetProcAddrFn);
using RuneGlSetSceneFn = int32_t (*)(void*, const char*);
using RuneGlRenderToSurfaceFn =
    int32_t (*)(void*, uint32_t, uint32_t, uint32_t, GetProcAddrFn);
using RuneGlWarmupBeginFn = int32_t (*)(void*, uint32_t, WarmupProgress*);
using RuneGlWarmupStepFn = int32_t (*)(void*, GetProcAddrFn, WarmupProgress*);
using RuneGlWarmupGetProgressFn = int32_t (*)(const void*, WarmupProgress*);
using RuneGlLyricsUploadLineFn =
    int32_t (*)(void*, uint32_t, uint32_t, uint32_t, const uint8_t*, size_t);
using RuneGlLyricsRemoveLineFn = int32_t (*)(void*, uint32_t);
using RuneGlLyricsClearFn = int32_t (*)(void*);
using RuneGlLyricsSetFrameFn = int32_t (*)(void*, const uint8_t*, size_t);
using RuneGlLyricsSetOverlayEnabledFn = int32_t (*)(void*, uint8_t);
using RuneGlCoverWallSetParamsFn = int32_t (*)(void*, const CoverWallParams*);
using RuneGlCoverWallUploadTextureFn =
    int32_t (*)(void*, uint32_t, uint32_t, const uint8_t*, size_t);
using RuneGlCoverWallClearTextureFn = int32_t (*)(void*);

struct HubSymbols {
  void* handle = nullptr;
  RuneGlCreateFn create = nullptr;
  RuneGlDestroyFn destroy = nullptr;
  RuneGlSetSceneFn set_scene = nullptr;
  RuneGlRenderToSurfaceFn render_to_surface = nullptr;
  RuneGlWarmupBeginFn warmup_begin = nullptr;
  RuneGlWarmupStepFn warmup_step = nullptr;
  RuneGlWarmupGetProgressFn warmup_get_progress = nullptr;
  RuneGlLyricsUploadLineFn lyrics_upload_line = nullptr;
  RuneGlLyricsRemoveLineFn lyrics_remove_line = nullptr;
  RuneGlLyricsClearFn lyrics_clear = nullptr;
  RuneGlLyricsSetFrameFn lyrics_set_frame = nullptr;
  RuneGlLyricsSetOverlayEnabledFn lyrics_set_overlay_enabled = nullptr;
  RuneGlCoverWallSetParamsFn cover_wall_set_params = nullptr;
  RuneGlCoverWallUploadTextureFn cover_wall_upload_texture = nullptr;
  RuneGlCoverWallClearTextureFn cover_wall_clear_texture = nullptr;
};

struct CreateOptions {
  uint32_t width = 2;
  uint32_t height = 2;
  std::string shader_dir;
  std::string asset_dir;
  std::string cache_dir;
  std::string scene_id;
};

uint32_t ClampDimension(int32_t value) {
  if (value < 2) {
    return 2u;
  }
  if (value > 8192) {
    return 8192u;
  }
  return static_cast<uint32_t>(value) & ~1u;
}

std::string JStringToStdString(JNIEnv* env, jstring jstr) {
  if (jstr == nullptr) {
    return std::string();
  }
  const char* chars = env->GetStringUTFChars(jstr, nullptr);
  if (chars == nullptr) {
    return std::string();
  }
  std::string result(chars);
  env->ReleaseStringUTFChars(jstr, chars);
  return result;
}

template <typename Fn>
bool LoadHubSymbol(void* handle, const char* name, Fn* out) {
  void* sym = dlsym(handle, name);
  if (sym == nullptr) {
    __android_log_print(ANDROID_LOG_ERROR, kLogTag,
                        "Missing symbol '%s' in libhub.so: %s", name,
                        dlerror());
    return false;
  }
  *out = reinterpret_cast<Fn>(sym);
  return true;
}

const void* ResolveGlProcAddr(const char* name) {
  if (name == nullptr) {
    return nullptr;
  }
  __eglMustCastToProperFunctionPointerType proc = eglGetProcAddress(name);
  if (proc != nullptr) {
    return reinterpret_cast<const void*>(proc);
  }
  return dlsym(RTLD_DEFAULT, name);
}

class RuneGlTextureAndroid {
 public:
  RuneGlTextureAndroid(CreateOptions options, ANativeWindow* initial_window)
      : options_(std::move(options)),
        initial_window_(initial_window),
        desired_width_(options_.width),
        desired_height_(options_.height),
        active_scene_(options_.scene_id) {}

  ~RuneGlTextureAndroid() { Dispose(); }

  RuneGlTextureAndroid(const RuneGlTextureAndroid&) = delete;
  RuneGlTextureAndroid& operator=(const RuneGlTextureAndroid&) = delete;

  bool StartAndWaitForInit() {
    render_thread_ =
        std::thread(&RuneGlTextureAndroid::RenderThreadMain, this);

    std::unique_lock<std::mutex> lock(mutex_);
    cv_done_.wait(lock, [this]() { return init_done_; });
    const bool ok = init_ok_;
    lock.unlock();

    if (!ok && render_thread_.joinable()) {
      render_thread_.join();
    }
    return ok;
  }

  void AttachSurface(ANativeWindow* new_window, uint32_t width,
                     uint32_t height) {
    std::unique_lock<std::mutex> lock(mutex_);
    if (stopping_ || stopped_) {
      lock.unlock();
      if (new_window != nullptr) {
        ANativeWindow_release(new_window);
      }
      return;
    }
    if (pending_window_ != nullptr) {
      ANativeWindow_release(pending_window_);
      pending_window_ = nullptr;
    }
    pending_surface_op_ = SurfaceOp::kAttach;
    pending_window_ = new_window;
    desired_width_ = width;
    desired_height_ = height;
    frame_requested_ = true;
    const uint64_t target_seq = ++surface_op_seq_;
    cv_.notify_one();

    cv_done_.wait(lock, [this, target_seq]() {
      return surface_op_done_seq_ >= target_seq || stopped_;
    });
  }

  void DetachSurface() {
    std::unique_lock<std::mutex> lock(mutex_);
    if (stopping_ || stopped_) {
      return;
    }
    if (pending_window_ != nullptr) {
      ANativeWindow_release(pending_window_);
      pending_window_ = nullptr;
    }
    pending_surface_op_ = SurfaceOp::kDetach;
    const uint64_t target_seq = ++surface_op_seq_;
    cv_.notify_one();

    cv_done_.wait(lock, [this, target_seq]() {
      return surface_op_done_seq_ >= target_seq || stopped_;
    });
  }

  void Resize(uint32_t width, uint32_t height) {
    {
      std::lock_guard<std::mutex> lock(mutex_);
      if (stopping_ || stopped_) {
        return;
      }
      desired_width_ = width;
      desired_height_ = height;
      frame_requested_ = true;
    }
    cv_.notify_one();
  }

  bool SetScene(const std::string& scene_id) {
    if (scene_id.empty()) {
      return false;
    }
    {
      std::lock_guard<std::mutex> lock(mutex_);
      if (stopping_ || stopped_) {
        return false;
      }
      pending_scene_id_ = scene_id;
      has_pending_scene_ = true;
      frame_requested_ = true;
    }
    cv_.notify_one();
    return true;
  }

  void SetPaused(bool paused) {
    {
      std::lock_guard<std::mutex> lock(mutex_);
      if (stopping_ || stopped_ || paused_ == paused) {
        return;
      }
      paused_ = paused;
      if (!paused_) {
        frame_requested_ = true;
      }
    }
    cv_.notify_one();
  }

  void RequestFrame() {
    {
      std::lock_guard<std::mutex> lock(mutex_);
      if (stopping_ || stopped_) {
        return;
      }
      frame_requested_ = true;
    }
    cv_.notify_one();
  }

  bool StartWarmup(uint32_t tier,
                   WarmupProgress* out_progress,
                   bool* out_active) {
    if (tier > 3u) {
      return false;
    }
    WarmupProgress snapshot{};
    bool active = false;
    {
      std::lock_guard<std::mutex> lock(mutex_);
      if (stopping_ || stopped_) {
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

  bool GetWarmupProgress(WarmupProgress* out_progress, bool* out_active) {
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

  bool LyricsUploadLine(uint32_t line_id, uint32_t width, uint32_t height,
                        std::vector<uint8_t> rgba) {
    {
      std::lock_guard<std::mutex> lock(mutex_);
      if (stopping_ || stopped_ || hub_.lyrics_upload_line == nullptr) {
        return false;
      }
      LyricsCmd cmd;
      cmd.kind = LyricsCmd::Kind::kUploadLine;
      cmd.line_id = line_id;
      cmd.width = width;
      cmd.height = height;
      cmd.bytes = std::move(rgba);
      pending_lyrics_cmds_.push_back(std::move(cmd));
      frame_requested_ = true;
    }
    cv_.notify_one();
    return true;
  }

  bool LyricsRemoveLine(uint32_t line_id) {
    {
      std::lock_guard<std::mutex> lock(mutex_);
      if (stopping_ || stopped_ || hub_.lyrics_remove_line == nullptr) {
        return false;
      }
      LyricsCmd cmd;
      cmd.kind = LyricsCmd::Kind::kRemoveLine;
      cmd.line_id = line_id;
      pending_lyrics_cmds_.push_back(std::move(cmd));
      frame_requested_ = true;
    }
    cv_.notify_one();
    return true;
  }

  bool LyricsClear() {
    {
      std::lock_guard<std::mutex> lock(mutex_);
      if (stopping_ || stopped_ || hub_.lyrics_clear == nullptr) {
        return false;
      }
      LyricsCmd cmd;
      cmd.kind = LyricsCmd::Kind::kClear;
      pending_lyrics_cmds_.push_back(std::move(cmd));
      has_pending_lyrics_frame_ = false;
      pending_lyrics_frame_bytes_.clear();
      last_lyrics_frame_bytes_.clear();
      frame_requested_ = true;
    }
    cv_.notify_one();
    return true;
  }

  bool LyricsSetFrameBytes(const uint8_t* data, size_t len) {
    if (data == nullptr || len == 0) {
      return false;
    }
    bool should_notify = false;
    {
      std::lock_guard<std::mutex> lock(mutex_);
      if (stopping_ || stopped_ || hub_.lyrics_set_frame == nullptr) {
        return false;
      }
      if (last_lyrics_frame_bytes_.size() == len &&
          std::memcmp(last_lyrics_frame_bytes_.data(), data, len) == 0) {
        return true;
      }
      pending_lyrics_frame_bytes_.assign(data, data + len);
      last_lyrics_frame_bytes_.assign(data, data + len);
      has_pending_lyrics_frame_ = true;
      frame_requested_ = true;
      should_notify = true;
    }
    if (should_notify) {
      cv_.notify_one();
    }
    return true;
  }

  bool LyricsSetFrame(std::vector<uint8_t> frame) {
    return LyricsSetFrameBytes(frame.data(), frame.size());
  }

  bool LyricsSetOverlayEnabled(bool enabled) {
    {
      std::lock_guard<std::mutex> lock(mutex_);
      if (stopping_ || stopped_ || hub_.lyrics_set_overlay_enabled == nullptr) {
        return false;
      }
      pending_lyrics_overlay_enabled_ = enabled;
      has_pending_lyrics_overlay_enabled_ = true;
      frame_requested_ = true;
    }
    cv_.notify_one();
    return true;
  }

  bool CoverWallSetParams(const CoverWallParams& params) {
    {
      std::lock_guard<std::mutex> lock(mutex_);
      if (stopping_ || stopped_ || hub_.cover_wall_set_params == nullptr) {
        return false;
      }
      pending_cover_wall_params_ = params;
      has_pending_cover_wall_params_ = true;
      frame_requested_ = true;
    }
    cv_.notify_one();
    return true;
  }

  bool CoverWallUploadTexture(uint32_t width, uint32_t height,
                              std::vector<uint8_t> rgba) {
    if (width == 0 || height == 0 || rgba.empty()) {
      return false;
    }
    {
      std::lock_guard<std::mutex> lock(mutex_);
      if (stopping_ || stopped_ || hub_.cover_wall_upload_texture == nullptr) {
        return false;
      }
      pending_cover_wall_tex_width_ = width;
      pending_cover_wall_tex_height_ = height;
      pending_cover_wall_tex_bytes_ = std::move(rgba);
      pending_cover_wall_tex_op_ = CoverWallTexOp::kUpload;
      frame_requested_ = true;
    }
    cv_.notify_one();
    return true;
  }

  bool CoverWallClearTexture() {
    {
      std::lock_guard<std::mutex> lock(mutex_);
      if (stopping_ || stopped_ || hub_.cover_wall_clear_texture == nullptr) {
        return false;
      }
      pending_cover_wall_tex_bytes_.clear();
      pending_cover_wall_tex_width_ = 0;
      pending_cover_wall_tex_height_ = 0;
      pending_cover_wall_tex_op_ = CoverWallTexOp::kClear;
      frame_requested_ = true;
    }
    cv_.notify_one();
    return true;
  }

  void Dispose() {
    {
      std::lock_guard<std::mutex> lock(mutex_);
      stopping_ = true;
      if (pending_window_ != nullptr) {
        ANativeWindow_release(pending_window_);
        pending_window_ = nullptr;
      }
      pending_surface_op_ = SurfaceOp::kNone;
    }
    cv_.notify_all();

    if (render_thread_.joinable()) {
      render_thread_.join();
    }
  }

 private:
  enum class SurfaceOp {
    kNone,
    kAttach,
    kDetach,
  };

  enum class CoverWallTexOp {
    kNone,
    kUpload,
    kClear,
  };

  struct LyricsCmd {
    enum class Kind {
      kUploadLine,
      kRemoveLine,
      kClear,
      kSetFrame,
    };
    Kind kind = Kind::kClear;
    uint32_t line_id = 0;
    uint32_t width = 0;
    uint32_t height = 0;
    std::vector<uint8_t> bytes;
  };

  bool LoadHubSymbols() {
    void* handle = dlopen("libhub.so", RTLD_LAZY | RTLD_NOLOAD);
    if (handle == nullptr) {
      handle = dlopen("libhub.so", RTLD_LAZY);
    }
    if (handle == nullptr) {
      __android_log_print(ANDROID_LOG_ERROR, kLogTag,
                          "dlopen(libhub.so) failed: %s", dlerror());
      return false;
    }

    HubSymbols syms{};
    syms.handle = handle;
    const bool ok =
        LoadHubSymbol(handle, "rune_gl_create", &syms.create) &&
        LoadHubSymbol(handle, "rune_gl_destroy", &syms.destroy) &&
        LoadHubSymbol(handle, "rune_gl_set_scene", &syms.set_scene) &&
        LoadHubSymbol(handle, "rune_gl_render_to_surface",
                      &syms.render_to_surface);
    if (!ok) {
      dlclose(handle);
      return false;
    }
    syms.warmup_begin = reinterpret_cast<RuneGlWarmupBeginFn>(
        dlsym(handle, "rune_gl_warmup_begin"));
    syms.warmup_step = reinterpret_cast<RuneGlWarmupStepFn>(
        dlsym(handle, "rune_gl_warmup_step"));
    syms.warmup_get_progress = reinterpret_cast<RuneGlWarmupGetProgressFn>(
        dlsym(handle, "rune_gl_warmup_get_progress"));
    syms.lyrics_upload_line = reinterpret_cast<RuneGlLyricsUploadLineFn>(
        dlsym(handle, "rune_gl_lyrics_upload_line"));
    syms.lyrics_remove_line = reinterpret_cast<RuneGlLyricsRemoveLineFn>(
        dlsym(handle, "rune_gl_lyrics_remove_line"));
    syms.lyrics_clear = reinterpret_cast<RuneGlLyricsClearFn>(
        dlsym(handle, "rune_gl_lyrics_clear"));
    syms.lyrics_set_frame = reinterpret_cast<RuneGlLyricsSetFrameFn>(
        dlsym(handle, "rune_gl_lyrics_set_frame"));
    syms.lyrics_set_overlay_enabled =
        reinterpret_cast<RuneGlLyricsSetOverlayEnabledFn>(
            dlsym(handle, "rune_gl_lyrics_set_overlay_enabled"));
    syms.cover_wall_set_params =
        reinterpret_cast<RuneGlCoverWallSetParamsFn>(
            dlsym(handle, "rune_gl_cover_wall_set_params"));
    syms.cover_wall_upload_texture =
        reinterpret_cast<RuneGlCoverWallUploadTextureFn>(
            dlsym(handle, "rune_gl_cover_wall_upload_texture"));
    syms.cover_wall_clear_texture =
        reinterpret_cast<RuneGlCoverWallClearTextureFn>(
            dlsym(handle, "rune_gl_cover_wall_clear_texture"));
    hub_ = syms;
    return true;
  }

  void UnloadHubSymbols() {
    if (hub_.handle != nullptr) {
      dlclose(hub_.handle);
    }
    hub_ = HubSymbols{};
  }

  void DetachWindowOnRenderThread() {
    if (egl_display_ != EGL_NO_DISPLAY) {
      if (egl_context_ != EGL_NO_CONTEXT &&
          pbuffer_surface_ != EGL_NO_SURFACE) {
        if (current_egl_surface_ != pbuffer_surface_) {
          eglMakeCurrent(egl_display_, pbuffer_surface_, pbuffer_surface_,
                         egl_context_);
          current_egl_surface_ = pbuffer_surface_;
        }
      } else {
        eglMakeCurrent(egl_display_, EGL_NO_SURFACE, EGL_NO_SURFACE,
                       EGL_NO_CONTEXT);
        current_egl_surface_ = EGL_NO_SURFACE;
      }
      if (window_surface_ != EGL_NO_SURFACE) {
        eglDestroySurface(egl_display_, window_surface_);
        window_surface_ = EGL_NO_SURFACE;
      }
    }
    if (active_window_ != nullptr) {
      ANativeWindow_release(active_window_);
      active_window_ = nullptr;
    }
  }

  bool AttachWindowOnRenderThread(ANativeWindow* window) {
    DetachWindowOnRenderThread();
    if (window == nullptr) {
      return true;
    }
    if (egl_display_ == EGL_NO_DISPLAY || egl_config_ == nullptr) {
      ANativeWindow_release(window);
      return false;
    }

    EGLSurface surface =
        eglCreateWindowSurface(egl_display_, egl_config_, window, nullptr);
    if (surface == EGL_NO_SURFACE) {
      __android_log_print(ANDROID_LOG_ERROR, kLogTag,
                          "eglCreateWindowSurface failed (0x%04X)",
                          static_cast<unsigned int>(eglGetError()));
      ANativeWindow_release(window);
      return false;
    }

    active_window_ = window;
    window_surface_ = surface;
    return true;
  }

  bool InitializeOnRenderThread() {
    if (!LoadHubSymbols()) {
      return false;
    }

    egl_display_ = eglGetDisplay(EGL_DEFAULT_DISPLAY);
    if (egl_display_ == EGL_NO_DISPLAY) {
      __android_log_print(ANDROID_LOG_ERROR, kLogTag,
                          "eglGetDisplay(EGL_DEFAULT_DISPLAY) failed (0x%04X)",
                          static_cast<unsigned int>(eglGetError()));
      return false;
    }

    EGLint major = 0;
    EGLint minor = 0;
    if (eglInitialize(egl_display_, &major, &minor) != EGL_TRUE) {
      __android_log_print(ANDROID_LOG_ERROR, kLogTag,
                          "eglInitialize failed (0x%04X)",
                          static_cast<unsigned int>(eglGetError()));
      egl_display_ = EGL_NO_DISPLAY;
      return false;
    }

    const EGLint config_attribs[] = {
        EGL_SURFACE_TYPE,
        EGL_WINDOW_BIT | EGL_PBUFFER_BIT,
        EGL_RENDERABLE_TYPE,
        EGL_OPENGL_ES3_BIT,
        EGL_RED_SIZE,
        8,
        EGL_GREEN_SIZE,
        8,
        EGL_BLUE_SIZE,
        8,
        EGL_ALPHA_SIZE,
        8,
        EGL_NONE,
    };
    EGLint num_configs = 0;
    if (eglChooseConfig(egl_display_, config_attribs, &egl_config_, 1,
                        &num_configs) != EGL_TRUE ||
        num_configs < 1 || egl_config_ == nullptr) {
      __android_log_print(ANDROID_LOG_ERROR, kLogTag,
                          "eglChooseConfig (ES3) failed (0x%04X)",
                          static_cast<unsigned int>(eglGetError()));
      return false;
    }

    const EGLint context_attribs[] = {
        EGL_CONTEXT_CLIENT_VERSION,
        3,
        EGL_NONE,
    };
    egl_context_ = eglCreateContext(egl_display_, egl_config_, EGL_NO_CONTEXT,
                                    context_attribs);
    if (egl_context_ == EGL_NO_CONTEXT) {
      __android_log_print(ANDROID_LOG_ERROR, kLogTag,
                          "eglCreateContext (ES3) failed (0x%04X)",
                          static_cast<unsigned int>(eglGetError()));
      return false;
    }

    const EGLint pbuffer_attribs[] = {
        EGL_WIDTH,
        1,
        EGL_HEIGHT,
        1,
        EGL_NONE,
    };
    pbuffer_surface_ =
        eglCreatePbufferSurface(egl_display_, egl_config_, pbuffer_attribs);
    if (pbuffer_surface_ == EGL_NO_SURFACE) {
      __android_log_print(ANDROID_LOG_ERROR, kLogTag,
                          "eglCreatePbufferSurface (1x1) failed (0x%04X)",
                          static_cast<unsigned int>(eglGetError()));
      return false;
    }

    if (eglMakeCurrent(egl_display_, pbuffer_surface_, pbuffer_surface_,
                       egl_context_) != EGL_TRUE) {
      __android_log_print(ANDROID_LOG_ERROR, kLogTag,
                          "eglMakeCurrent (pbuffer) failed (0x%04X)",
                          static_cast<unsigned int>(eglGetError()));
      return false;
    }
    current_egl_surface_ = pbuffer_surface_;

    const char* shader_dir =
        options_.shader_dir.empty() ? nullptr : options_.shader_dir.c_str();
    const char* asset_dir =
        options_.asset_dir.empty() ? nullptr : options_.asset_dir.c_str();
    const char* cache_dir =
        options_.cache_dir.empty() ? nullptr : options_.cache_dir.c_str();

    rust_renderer_ = hub_.create(shader_dir, asset_dir, cache_dir);
    if (rust_renderer_ == nullptr) {
      __android_log_print(ANDROID_LOG_ERROR, kLogTag,
                          "rune_gl_create returned null");
      return false;
    }

    if (!options_.scene_id.empty()) {
      const int32_t rc =
          hub_.set_scene(rust_renderer_, options_.scene_id.c_str());
      if (rc != 0) {
        __android_log_print(ANDROID_LOG_ERROR, kLogTag,
                            "rune_gl_set_scene('%s') failed with %d",
                            options_.scene_id.c_str(), rc);
        return false;
      }
    }

    ANativeWindow* initial = initial_window_;
    initial_window_ = nullptr;
    if (initial != nullptr && !AttachWindowOnRenderThread(initial)) {
      return false;
    }

    return true;
  }

  void ShutdownOnRenderThread() {
    if (initial_window_ != nullptr) {
      ANativeWindow_release(initial_window_);
      initial_window_ = nullptr;
    }

    {
      std::lock_guard<std::mutex> lock(mutex_);
      if (pending_window_ != nullptr) {
        ANativeWindow_release(pending_window_);
        pending_window_ = nullptr;
      }
      pending_surface_op_ = SurfaceOp::kNone;
    }

    // Always bind the 1x1 Pbuffer surface so rune_gl_destroy can release GL
    // objects with a valid current EGLContext even after window detachment.
    if (rust_renderer_ != nullptr && hub_.destroy != nullptr) {
      if (egl_display_ != EGL_NO_DISPLAY && egl_context_ != EGL_NO_CONTEXT &&
          pbuffer_surface_ != EGL_NO_SURFACE &&
          eglMakeCurrent(egl_display_, pbuffer_surface_, pbuffer_surface_,
                         egl_context_) == EGL_TRUE) {
        hub_.destroy(rust_renderer_, &ResolveGlProcAddr);
      } else {
        hub_.destroy(rust_renderer_, nullptr);
      }
      rust_renderer_ = nullptr;
    }

    DetachWindowOnRenderThread();

    if (egl_display_ != EGL_NO_DISPLAY) {
      eglMakeCurrent(egl_display_, EGL_NO_SURFACE, EGL_NO_SURFACE,
                     EGL_NO_CONTEXT);
      if (pbuffer_surface_ != EGL_NO_SURFACE) {
        eglDestroySurface(egl_display_, pbuffer_surface_);
        pbuffer_surface_ = EGL_NO_SURFACE;
      }
      if (egl_context_ != EGL_NO_CONTEXT) {
        eglDestroyContext(egl_display_, egl_context_);
        egl_context_ = EGL_NO_CONTEXT;
      }
      // Never call eglTerminate on Android's process-shared EGL_DEFAULT_DISPLAY
      // because Flutter's engine shares the same EGLDisplay.
      egl_display_ = EGL_NO_DISPLAY;
    }

    eglReleaseThread();
    UnloadHubSymbols();

    {
      std::lock_guard<std::mutex> lock(mutex_);
      stopped_ = true;
    }
    cv_done_.notify_all();
  }

  void RenderThreadMain() {
    ScopedJniThreadAttach jni_attach("rune-gl-render");
    const bool ok = InitializeOnRenderThread();
    {
      std::lock_guard<std::mutex> lock(mutex_);
      init_ok_ = ok;
      init_done_ = true;
    }
    cv_done_.notify_all();

    if (!ok) {
      ShutdownOnRenderThread();
      return;
    }

    auto next_cover_wall_tick = std::chrono::steady_clock::now();
    std::vector<uint8_t> lyrics_frame_bytes;

    for (;;) {
      SurfaceOp surface_op = SurfaceOp::kNone;
      ANativeWindow* next_window = nullptr;
      uint64_t surface_seq = 0;
      std::string scene_to_set;
      bool apply_scene = false;
      bool should_render = false;
      bool run_warmup_begin = false;
      uint32_t warmup_tier = 2;
      bool run_warmup_step = false;
      uint32_t target_w = 2;
      uint32_t target_h = 2;
      std::deque<LyricsCmd> lyrics_cmds;
      bool apply_lyrics_frame = false;
      lyrics_frame_bytes.clear();
      bool apply_lyrics_overlay_enabled = false;
      bool lyrics_overlay_enabled = false;
      bool apply_cover_wall_params = false;
      CoverWallParams cover_wall_params{};
      CoverWallTexOp cover_wall_tex_op = CoverWallTexOp::kNone;
      uint32_t cover_wall_tex_width = 0;
      uint32_t cover_wall_tex_height = 0;
      std::vector<uint8_t> cover_wall_tex_bytes;
      const bool has_window =
          window_surface_ != EGL_NO_SURFACE && active_window_ != nullptr;

      {
        std::unique_lock<std::mutex> lock(mutex_);
        auto has_work = [this]() {
          return stopping_ || pending_surface_op_ != SurfaceOp::kNone ||
                 has_pending_scene_ || warmup_begin_pending_ ||
                 warmup_active_ || !pending_lyrics_cmds_.empty() ||
                 has_pending_lyrics_frame_ ||
                 has_pending_lyrics_overlay_enabled_ ||
                 has_pending_cover_wall_params_ ||
                 pending_cover_wall_tex_op_ != CoverWallTexOp::kNone ||
                 frame_requested_;
        };
        const bool auto_pace_cover_wall =
            IsCoverWallScene(active_scene_) && !paused_ && has_window &&
            !warmup_active_ && !warmup_begin_pending_;
        if (auto_pace_cover_wall) {
          const bool woken =
              cv_.wait_until(lock, next_cover_wall_tick, has_work);
          if (!woken && !stopping_) {
            should_render = true;
          }
        } else {
          cv_.wait(lock, has_work);
        }

        if (stopping_) {
          break;
        }

        if (!pending_lyrics_cmds_.empty()) {
          lyrics_cmds.swap(pending_lyrics_cmds_);
        }

        if (has_pending_lyrics_frame_) {
          lyrics_frame_bytes.swap(pending_lyrics_frame_bytes_);
          pending_lyrics_frame_bytes_.clear();
          has_pending_lyrics_frame_ = false;
          apply_lyrics_frame = true;
        }

        if (has_pending_lyrics_overlay_enabled_) {
          lyrics_overlay_enabled = pending_lyrics_overlay_enabled_;
          has_pending_lyrics_overlay_enabled_ = false;
          apply_lyrics_overlay_enabled = true;
        }

        if (has_pending_cover_wall_params_) {
          cover_wall_params = pending_cover_wall_params_;
          has_pending_cover_wall_params_ = false;
          apply_cover_wall_params = true;
        }

        if (pending_cover_wall_tex_op_ != CoverWallTexOp::kNone) {
          cover_wall_tex_op = pending_cover_wall_tex_op_;
          cover_wall_tex_width = pending_cover_wall_tex_width_;
          cover_wall_tex_height = pending_cover_wall_tex_height_;
          cover_wall_tex_bytes.swap(pending_cover_wall_tex_bytes_);
          pending_cover_wall_tex_bytes_.clear();
          pending_cover_wall_tex_width_ = 0;
          pending_cover_wall_tex_height_ = 0;
          pending_cover_wall_tex_op_ = CoverWallTexOp::kNone;
        }

        if (pending_surface_op_ != SurfaceOp::kNone) {
          surface_op = pending_surface_op_;
          pending_surface_op_ = SurfaceOp::kNone;
          next_window = pending_window_;
          pending_window_ = nullptr;
          surface_seq = surface_op_seq_;
        }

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
        should_render = should_render || frame_requested_;
        frame_requested_ = false;
        target_w = desired_width_;
        target_h = desired_height_;
      }

      if (surface_op == SurfaceOp::kDetach) {
        DetachWindowOnRenderThread();
        {
          std::lock_guard<std::mutex> lock(mutex_);
          if (surface_seq > surface_op_done_seq_) {
            surface_op_done_seq_ = surface_seq;
          }
        }
        cv_done_.notify_all();
      } else if (surface_op == SurfaceOp::kAttach) {
        AttachWindowOnRenderThread(next_window);
        {
          std::lock_guard<std::mutex> lock(mutex_);
          if (surface_seq > surface_op_done_seq_) {
            surface_op_done_seq_ = surface_seq;
          }
        }
        cv_done_.notify_all();
      }

      if (apply_scene && rust_renderer_ != nullptr &&
          hub_.set_scene != nullptr) {
        const int32_t rc = hub_.set_scene(rust_renderer_, scene_to_set.c_str());
        if (rc == 0) {
          active_scene_ = scene_to_set;
          next_cover_wall_tick = std::chrono::steady_clock::now();
        } else {
          __android_log_print(ANDROID_LOG_WARN, kLogTag,
                              "rune_gl_set_scene('%s') failed with %d",
                              scene_to_set.c_str(), rc);
        }
      }

      if (!lyrics_cmds.empty() && rust_renderer_ != nullptr) {
        for (const auto& cmd : lyrics_cmds) {
          switch (cmd.kind) {
            case LyricsCmd::Kind::kUploadLine:
              if (hub_.lyrics_upload_line != nullptr) {
                hub_.lyrics_upload_line(rust_renderer_, cmd.line_id, cmd.width,
                                        cmd.height, cmd.bytes.data(),
                                        cmd.bytes.size());
              }
              break;
            case LyricsCmd::Kind::kRemoveLine:
              if (hub_.lyrics_remove_line != nullptr) {
                hub_.lyrics_remove_line(rust_renderer_, cmd.line_id);
              }
              break;
            case LyricsCmd::Kind::kClear:
              if (hub_.lyrics_clear != nullptr) {
                hub_.lyrics_clear(rust_renderer_);
              }
              break;
            case LyricsCmd::Kind::kSetFrame:
              if (hub_.lyrics_set_frame != nullptr) {
                hub_.lyrics_set_frame(rust_renderer_, cmd.bytes.data(),
                                      cmd.bytes.size());
              }
              break;
          }
        }
      }

      if (apply_lyrics_frame && rust_renderer_ != nullptr &&
          hub_.lyrics_set_frame != nullptr) {
        hub_.lyrics_set_frame(rust_renderer_, lyrics_frame_bytes.data(),
                              lyrics_frame_bytes.size());
      }

      if (apply_lyrics_overlay_enabled && rust_renderer_ != nullptr &&
          hub_.lyrics_set_overlay_enabled != nullptr) {
        hub_.lyrics_set_overlay_enabled(rust_renderer_,
                                        lyrics_overlay_enabled ? 1u : 0u);
      }

      if (apply_cover_wall_params && rust_renderer_ != nullptr &&
          hub_.cover_wall_set_params != nullptr) {
        hub_.cover_wall_set_params(rust_renderer_, &cover_wall_params);
      }

      if (cover_wall_tex_op == CoverWallTexOp::kUpload &&
          rust_renderer_ != nullptr &&
          hub_.cover_wall_upload_texture != nullptr) {
        hub_.cover_wall_upload_texture(
            rust_renderer_, cover_wall_tex_width, cover_wall_tex_height,
            cover_wall_tex_bytes.data(), cover_wall_tex_bytes.size());
      } else if (cover_wall_tex_op == CoverWallTexOp::kClear &&
                 rust_renderer_ != nullptr &&
                 hub_.cover_wall_clear_texture != nullptr) {
        hub_.cover_wall_clear_texture(rust_renderer_);
      }

      if (run_warmup_step && rust_renderer_ != nullptr) {
        bool pbuffer_ok = pbuffer_surface_ != EGL_NO_SURFACE;
        if (pbuffer_ok && current_egl_surface_ != pbuffer_surface_) {
          pbuffer_ok = eglMakeCurrent(egl_display_, pbuffer_surface_,
                                      pbuffer_surface_, egl_context_) ==
                       EGL_TRUE;
          if (pbuffer_ok) {
            current_egl_surface_ = pbuffer_surface_;
          }
        }
        if (pbuffer_ok) {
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
        } else {
          std::lock_guard<std::mutex> lock(mutex_);
          warmup_progress_ = WarmupProgress{0, 0, 1.0f, 0.0f, -1, 1};
          warmup_has_progress_ = true;
          if (!warmup_begin_pending_) {
            warmup_active_ = false;
          }
        }
      }

      if (!should_render || window_surface_ == EGL_NO_SURFACE ||
          active_window_ == nullptr || rust_renderer_ == nullptr) {
        continue;
      }

      if (current_egl_surface_ != window_surface_) {
        if (eglMakeCurrent(egl_display_, window_surface_, window_surface_,
                           egl_context_) != EGL_TRUE) {
          __android_log_print(
              ANDROID_LOG_WARN, kLogTag,
              "eglMakeCurrent (window) failed (0x%04X); detaching",
              static_cast<unsigned int>(eglGetError()));
          DetachWindowOnRenderThread();
          continue;
        }
        current_egl_surface_ = window_surface_;
      }

      const int32_t rc = hub_.render_to_surface(
          rust_renderer_, target_w, target_h, kSurfaceFlagFlipY,
          &ResolveGlProcAddr);
      if (IsCoverWallScene(active_scene_)) {
        next_cover_wall_tick =
            std::chrono::steady_clock::now() + kCoverWallFrameInterval;
      }
      if (rc == 0) {
        // T0 AB-frame Phase A completed offscreen render and flushed; skip
        // eglSwapBuffers until Phase B presents on the next VSync.
        continue;
      }
      if (rc != 1) {
        ++render_error_log_count_;
        if (render_error_log_count_ <= 5 ||
            render_error_log_count_ % 60 == 0) {
          __android_log_print(
              ANDROID_LOG_WARN, kLogTag,
              "rune_gl_render_to_surface failed with %d (count=%u)", rc,
              render_error_log_count_);
        }
        continue;
      }

      if (eglSwapBuffers(egl_display_, window_surface_) != EGL_TRUE) {
        const EGLint err = eglGetError();
        __android_log_print(ANDROID_LOG_WARN, kLogTag,
                            "eglSwapBuffers failed (0x%04X)",
                            static_cast<unsigned int>(err));
        if (err == EGL_BAD_SURFACE || err == EGL_BAD_NATIVE_WINDOW ||
            err == EGL_CONTEXT_LOST) {
          DetachWindowOnRenderThread();
        }
      }
    }

    ShutdownOnRenderThread();
  }

  CreateOptions options_;
  ANativeWindow* initial_window_ = nullptr;

  HubSymbols hub_{};
  void* rust_renderer_ = nullptr;

  EGLDisplay egl_display_ = EGL_NO_DISPLAY;
  EGLConfig egl_config_ = nullptr;
  EGLContext egl_context_ = EGL_NO_CONTEXT;
  EGLSurface pbuffer_surface_ = EGL_NO_SURFACE;
  EGLSurface window_surface_ = EGL_NO_SURFACE;
  EGLSurface current_egl_surface_ = EGL_NO_SURFACE;
  ANativeWindow* active_window_ = nullptr;

  std::thread render_thread_;
  std::mutex mutex_;
  std::condition_variable cv_;
  std::condition_variable cv_done_;

  bool init_done_ = false;
  bool init_ok_ = false;
  bool stopping_ = false;
  bool stopped_ = false;

  SurfaceOp pending_surface_op_ = SurfaceOp::kNone;
  ANativeWindow* pending_window_ = nullptr;
  uint64_t surface_op_seq_ = 0;
  uint64_t surface_op_done_seq_ = 0;

  uint32_t desired_width_ = 2;
  uint32_t desired_height_ = 2;
  bool frame_requested_ = false;
  bool paused_ = false;
  bool has_pending_scene_ = false;
  std::string pending_scene_id_;
  std::string active_scene_;
  bool warmup_begin_pending_ = false;
  uint32_t pending_warmup_tier_ = 2;
  bool warmup_active_ = false;
  uint32_t render_error_log_count_ = 0;
  bool warmup_has_progress_ = false;
  WarmupProgress warmup_progress_{};
  std::deque<LyricsCmd> pending_lyrics_cmds_;
  bool has_pending_lyrics_frame_ = false;
  std::vector<uint8_t> pending_lyrics_frame_bytes_;
  std::vector<uint8_t> last_lyrics_frame_bytes_;
  bool has_pending_lyrics_overlay_enabled_ = false;
  bool pending_lyrics_overlay_enabled_ = false;
  bool has_pending_cover_wall_params_ = false;
  CoverWallParams pending_cover_wall_params_{};
  CoverWallTexOp pending_cover_wall_tex_op_ = CoverWallTexOp::kNone;
  uint32_t pending_cover_wall_tex_width_ = 0;
  uint32_t pending_cover_wall_tex_height_ = 0;
  std::vector<uint8_t> pending_cover_wall_tex_bytes_;
};

std::mutex g_handles_mutex;
std::unordered_set<int64_t> g_live_handles;

jlong NativeCreate(JNIEnv* env, jobject /*thiz*/, jobject surface, jint width,
                   jint height, jstring shader_dir, jstring asset_dir,
                   jstring cache_dir, jstring scene_id) {
  CreateOptions opts;
  opts.width = ClampDimension(width);
  opts.height = ClampDimension(height);
  opts.shader_dir = JStringToStdString(env, shader_dir);
  opts.asset_dir = JStringToStdString(env, asset_dir);
  opts.cache_dir = JStringToStdString(env, cache_dir);
  opts.scene_id = JStringToStdString(env, scene_id);

  ANativeWindow* window = nullptr;
  if (surface != nullptr) {
    window = ANativeWindow_fromSurface(env, surface);
    if (window == nullptr) {
      __android_log_print(ANDROID_LOG_ERROR, kLogTag,
                          "ANativeWindow_fromSurface returned null");
      return 0;
    }
  }

  auto* instance = new RuneGlTextureAndroid(std::move(opts), window);
  if (!instance->StartAndWaitForInit()) {
    delete instance;
    return 0;
  }
  const int64_t handle = reinterpret_cast<int64_t>(instance);
  {
    std::lock_guard<std::mutex> lock(g_handles_mutex);
    g_live_handles.insert(handle);
  }
  return static_cast<jlong>(handle);
}

void NativeAttachSurface(JNIEnv* env, jobject /*thiz*/, jlong handle,
                         jobject surface, jint width, jint height) {
  if (handle == 0 || surface == nullptr) {
    return;
  }
  ANativeWindow* window = ANativeWindow_fromSurface(env, surface);
  if (window == nullptr) {
    __android_log_print(ANDROID_LOG_ERROR, kLogTag,
                        "ANativeWindow_fromSurface returned null on attach");
    return;
  }
  auto* instance = reinterpret_cast<RuneGlTextureAndroid*>(handle);
  instance->AttachSurface(window, ClampDimension(width),
                          ClampDimension(height));
}

void NativeDetachSurface(JNIEnv* /*env*/, jobject /*thiz*/, jlong handle) {
  if (handle == 0) {
    return;
  }
  auto* instance = reinterpret_cast<RuneGlTextureAndroid*>(handle);
  instance->DetachSurface();
}

void NativeResize(JNIEnv* /*env*/, jobject /*thiz*/, jlong handle, jint width,
                  jint height) {
  if (handle == 0) {
    return;
  }
  auto* instance = reinterpret_cast<RuneGlTextureAndroid*>(handle);
  instance->Resize(ClampDimension(width), ClampDimension(height));
}

jboolean NativeSetScene(JNIEnv* env, jobject /*thiz*/, jlong handle,
                        jstring scene_id) {
  if (handle == 0 || scene_id == nullptr) {
    return JNI_FALSE;
  }
  auto* instance = reinterpret_cast<RuneGlTextureAndroid*>(handle);
  const std::string id = JStringToStdString(env, scene_id);
  return instance->SetScene(id) ? JNI_TRUE : JNI_FALSE;
}

void NativeSetPaused(JNIEnv* /*env*/, jobject /*thiz*/, jlong handle,
                     jboolean paused) {
  if (handle == 0) {
    return;
  }
  auto* instance = reinterpret_cast<RuneGlTextureAndroid*>(handle);
  instance->SetPaused(paused == JNI_TRUE);
}

void NativeRequestFrame(JNIEnv* /*env*/, jobject /*thiz*/, jlong handle) {
  if (handle == 0) {
    return;
  }
  auto* instance = reinterpret_cast<RuneGlTextureAndroid*>(handle);
  instance->RequestFrame();
}

jdoubleArray EncodeWarmupProgressArray(JNIEnv* env,
                                       const WarmupProgress& p,
                                       bool active) {
  jdoubleArray arr = env->NewDoubleArray(7);
  if (arr == nullptr) {
    return nullptr;
  }
  const jdouble values[7] = {
      active ? 1.0 : 0.0,
      static_cast<jdouble>(p.completed_steps),
      static_cast<jdouble>(p.total_steps),
      static_cast<jdouble>(p.progress),
      static_cast<jdouble>(p.eta_seconds),
      static_cast<jdouble>(p.current_scene_id),
      p.is_complete != 0 ? 1.0 : 0.0,
  };
  env->SetDoubleArrayRegion(arr, 0, 7, values);
  return arr;
}

jdoubleArray NativeStartWarmup(JNIEnv* env, jobject /*thiz*/, jlong handle,
                               jint tier) {
  if (handle == 0 || tier < 0 || tier > 3) {
    return nullptr;
  }
  auto* instance = reinterpret_cast<RuneGlTextureAndroid*>(handle);
  WarmupProgress progress{};
  bool active = false;
  if (!instance->StartWarmup(static_cast<uint32_t>(tier), &progress, &active)) {
    return nullptr;
  }
  return EncodeWarmupProgressArray(env, progress, active);
}

jdoubleArray NativeGetWarmupProgress(JNIEnv* env, jobject /*thiz*/,
                                     jlong handle) {
  if (handle == 0) {
    return nullptr;
  }
  auto* instance = reinterpret_cast<RuneGlTextureAndroid*>(handle);
  WarmupProgress progress{};
  bool active = false;
  if (!instance->GetWarmupProgress(&progress, &active)) {
    return nullptr;
  }
  return EncodeWarmupProgressArray(env, progress, active);
}

jboolean NativeLyricsUploadLine(JNIEnv* env, jobject /*thiz*/, jlong handle,
                                 jint line_id, jint width, jint height,
                                 jbyteArray rgba) {
  if (handle == 0 || rgba == nullptr || width <= 0 || height <= 0) {
    return JNI_FALSE;
  }
  const jsize len = env->GetArrayLength(rgba);
  if (len <= 0) {
    return JNI_FALSE;
  }
  std::vector<uint8_t> buf(static_cast<size_t>(len));
  env->GetByteArrayRegion(rgba, 0, len, reinterpret_cast<jbyte*>(buf.data()));
  auto* instance = reinterpret_cast<RuneGlTextureAndroid*>(handle);
  return instance->LyricsUploadLine(static_cast<uint32_t>(line_id),
                                    static_cast<uint32_t>(width),
                                    static_cast<uint32_t>(height),
                                    std::move(buf))
             ? JNI_TRUE
             : JNI_FALSE;
}

jboolean NativeLyricsRemoveLine(JNIEnv* /*env*/, jobject /*thiz*/, jlong handle,
                                 jint line_id) {
  if (handle == 0) {
    return JNI_FALSE;
  }
  auto* instance = reinterpret_cast<RuneGlTextureAndroid*>(handle);
  return instance->LyricsRemoveLine(static_cast<uint32_t>(line_id)) ? JNI_TRUE
                                                                    : JNI_FALSE;
}

jboolean NativeLyricsClear(JNIEnv* /*env*/, jobject /*thiz*/, jlong handle) {
  if (handle == 0) {
    return JNI_FALSE;
  }
  auto* instance = reinterpret_cast<RuneGlTextureAndroid*>(handle);
  return instance->LyricsClear() ? JNI_TRUE : JNI_FALSE;
}

jboolean NativeLyricsSetFrame(JNIEnv* env, jobject /*thiz*/, jlong handle,
                              jbyteArray frame) {
  if (handle == 0 || frame == nullptr) {
    return JNI_FALSE;
  }
  const jsize len = env->GetArrayLength(frame);
  if (len <= 0) {
    return JNI_FALSE;
  }
  std::vector<uint8_t> buf(static_cast<size_t>(len));
  env->GetByteArrayRegion(frame, 0, len, reinterpret_cast<jbyte*>(buf.data()));
  auto* instance = reinterpret_cast<RuneGlTextureAndroid*>(handle);
  return instance->LyricsSetFrame(std::move(buf)) ? JNI_TRUE : JNI_FALSE;
}

jboolean NativeLyricsSetOverlayEnabled(JNIEnv* /*env*/, jobject /*thiz*/,
                                       jlong handle, jboolean enabled) {
  if (handle == 0) {
    return JNI_FALSE;
  }
  auto* instance = reinterpret_cast<RuneGlTextureAndroid*>(handle);
  return instance->LyricsSetOverlayEnabled(enabled == JNI_TRUE) ? JNI_TRUE
                                                                : JNI_FALSE;
}

jboolean NativeCoverWallSetParams(JNIEnv* env, jobject /*thiz*/, jlong handle,
                                  jfloatArray floats, jboolean has_time_override,
                                  jboolean is_dark) {
  if (handle == 0 || floats == nullptr) {
    return JNI_FALSE;
  }
  const jsize len = env->GetArrayLength(floats);
  if (len < 26) {
    return JNI_FALSE;
  }
  jfloat f[26];
  env->GetFloatArrayRegion(floats, 0, 26, f);
  CoverWallParams params{};
  params.color_r = f[0];
  params.color_g = f[1];
  params.color_b = f[2];
  params.color2_r = f[3];
  params.color2_g = f[4];
  params.color2_b = f[5];
  params.shadow_r = f[6];
  params.shadow_g = f[7];
  params.shadow_b = f[8];
  params.bg_r = f[9];
  params.bg_g = f[10];
  params.bg_b = f[11];
  params.mult_x = f[12];
  params.mult_y = f[13];
  params.hue_deg = f[14];
  params.brightness = f[15];
  params.mouse_influence = f[16];
  params.scale = f[17];
  params.noise = f[18];
  params.bw = f[19];
  params.mouse_x = f[20];
  params.mouse_y = f[21];
  params.scrim_from = f[22];
  params.scrim_to = f[23];
  params.scrim_radius = f[24];
  params.time_override = f[25];
  params.has_time_override = has_time_override == JNI_TRUE ? 1u : 0u;
  params.is_dark = is_dark == JNI_TRUE ? 1u : 0u;
  auto* instance = reinterpret_cast<RuneGlTextureAndroid*>(handle);
  return instance->CoverWallSetParams(params) ? JNI_TRUE : JNI_FALSE;
}

jboolean NativeCoverWallUploadTexture(JNIEnv* env, jobject /*thiz*/,
                                      jlong handle, jint width, jint height,
                                      jbyteArray rgba) {
  if (handle == 0 || rgba == nullptr || width <= 0 || height <= 0) {
    return JNI_FALSE;
  }
  const jsize len = env->GetArrayLength(rgba);
  if (len <= 0) {
    return JNI_FALSE;
  }
  std::vector<uint8_t> buf(static_cast<size_t>(len));
  env->GetByteArrayRegion(rgba, 0, len, reinterpret_cast<jbyte*>(buf.data()));
  auto* instance = reinterpret_cast<RuneGlTextureAndroid*>(handle);
  return instance->CoverWallUploadTexture(static_cast<uint32_t>(width),
                                          static_cast<uint32_t>(height),
                                          std::move(buf))
             ? JNI_TRUE
             : JNI_FALSE;
}

jboolean NativeCoverWallClearTexture(JNIEnv* /*env*/, jobject /*thiz*/,
                                     jlong handle) {
  if (handle == 0) {
    return JNI_FALSE;
  }
  auto* instance = reinterpret_cast<RuneGlTextureAndroid*>(handle);
  return instance->CoverWallClearTexture() ? JNI_TRUE : JNI_FALSE;
}

void NativeDispose(JNIEnv* /*env*/, jobject /*thiz*/, jlong handle) {
  if (handle == 0) {
    return;
  }
  {
    std::lock_guard<std::mutex> lock(g_handles_mutex);
    g_live_handles.erase(static_cast<int64_t>(handle));
  }
  auto* instance = reinterpret_cast<RuneGlTextureAndroid*>(handle);
  delete instance;
}

const JNINativeMethod kNativeMethods[] = {
    {"nativeCreate",
     "(Landroid/view/Surface;IILjava/lang/String;Ljava/lang/String;"
     "Ljava/lang/String;Ljava/lang/String;)J",
     reinterpret_cast<void*>(&NativeCreate)},
    {"nativeAttachSurface", "(JLandroid/view/Surface;II)V",
     reinterpret_cast<void*>(&NativeAttachSurface)},
    {"nativeDetachSurface", "(J)V",
     reinterpret_cast<void*>(&NativeDetachSurface)},
    {"nativeResize", "(JII)V", reinterpret_cast<void*>(&NativeResize)},
    {"nativeSetScene", "(JLjava/lang/String;)Z",
     reinterpret_cast<void*>(&NativeSetScene)},
    {"nativeSetPaused", "(JZ)V",
     reinterpret_cast<void*>(&NativeSetPaused)},
    {"nativeRequestFrame", "(J)V",
     reinterpret_cast<void*>(&NativeRequestFrame)},
    {"nativeStartWarmup", "(JI)[D",
     reinterpret_cast<void*>(&NativeStartWarmup)},
    {"nativeGetWarmupProgress", "(J)[D",
     reinterpret_cast<void*>(&NativeGetWarmupProgress)},
    {"nativeLyricsUploadLine", "(JIII[B)Z",
     reinterpret_cast<void*>(&NativeLyricsUploadLine)},
    {"nativeLyricsRemoveLine", "(JI)Z",
     reinterpret_cast<void*>(&NativeLyricsRemoveLine)},
    {"nativeLyricsClear", "(J)Z",
     reinterpret_cast<void*>(&NativeLyricsClear)},
    {"nativeLyricsSetFrame", "(J[B)Z",
     reinterpret_cast<void*>(&NativeLyricsSetFrame)},
    {"nativeLyricsSetOverlayEnabled", "(JZ)Z",
     reinterpret_cast<void*>(&NativeLyricsSetOverlayEnabled)},
    {"nativeCoverWallSetParams", "(J[FZZ)Z",
     reinterpret_cast<void*>(&NativeCoverWallSetParams)},
    {"nativeCoverWallUploadTexture", "(JII[B)Z",
     reinterpret_cast<void*>(&NativeCoverWallUploadTexture)},
    {"nativeCoverWallClearTexture", "(J)Z",
     reinterpret_cast<void*>(&NativeCoverWallClearTexture)},
    {"nativeDispose", "(J)V", reinterpret_cast<void*>(&NativeDispose)},
};

}  // namespace

}  // namespace rune_gl

extern "C" JNIEXPORT jint JNICALL JNI_OnLoad(JavaVM* vm, void* /*reserved*/) {
  rune_gl::g_java_vm.store(vm, std::memory_order_release);
  JNIEnv* env = nullptr;
  if (vm->GetEnv(reinterpret_cast<void**>(&env), JNI_VERSION_1_6) != JNI_OK ||
      env == nullptr) {
    return JNI_ERR;
  }

  jclass clazz = env->FindClass("ci/not/rune_gl_texture/RuneGlTexturePlugin");
  if (clazz == nullptr) {
    return JNI_ERR;
  }

  const jint count = static_cast<jint>(sizeof(rune_gl::kNativeMethods) /
                                       sizeof(rune_gl::kNativeMethods[0]));
  if (env->RegisterNatives(clazz, rune_gl::kNativeMethods, count) != JNI_OK) {
    env->DeleteLocalRef(clazz);
    return JNI_ERR;
  }

  env->DeleteLocalRef(clazz);
  return JNI_VERSION_1_6;
}

extern "C" __attribute__((visibility("default"))) int64_t
rune_gl_android_alloc_frame_buf(size_t size) {
  if (size == 0) {
    return 0;
  }
  return reinterpret_cast<int64_t>(std::malloc(size));
}

extern "C" __attribute__((visibility("default"))) void
rune_gl_android_free_frame_buf(int64_t ptr) {
  if (ptr != 0) {
    std::free(reinterpret_cast<void*>(ptr));
  }
}

extern "C" __attribute__((visibility("default"))) int32_t
rune_gl_android_lyrics_set_frame(int64_t handle, const uint8_t* ptr,
                                 size_t len) {
  if (handle == 0 || ptr == nullptr || len == 0) {
    return -1;
  }
  std::lock_guard<std::mutex> lock(rune_gl::g_handles_mutex);
  if (rune_gl::g_live_handles.find(handle) == rune_gl::g_live_handles.end()) {
    return -2;
  }
  auto* instance = reinterpret_cast<rune_gl::RuneGlTextureAndroid*>(handle);
  return instance->LyricsSetFrameBytes(ptr, len) ? 0 : -3;
}

extern "C" __attribute__((visibility("default"))) int32_t
rune_gl_android_lyrics_set_overlay_enabled(int64_t handle, uint8_t enabled) {
  if (handle == 0) {
    return -1;
  }
  std::lock_guard<std::mutex> lock(rune_gl::g_handles_mutex);
  if (rune_gl::g_live_handles.find(handle) == rune_gl::g_live_handles.end()) {
    return -2;
  }
  auto* instance = reinterpret_cast<rune_gl::RuneGlTextureAndroid*>(handle);
  return instance->LyricsSetOverlayEnabled(enabled != 0) ? 0 : -3;
}
