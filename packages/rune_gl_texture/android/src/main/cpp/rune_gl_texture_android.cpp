#include <EGL/egl.h>
#include <EGL/eglext.h>
#include <GLES3/gl3.h>
#include <android/log.h>
#include <android/native_window.h>
#include <android/native_window_jni.h>
#include <dlfcn.h>
#include <jni.h>

#include <condition_variable>
#include <cstdint>
#include <mutex>
#include <string>
#include <thread>
#include <utility>

#ifndef EGL_OPENGL_ES3_BIT
#define EGL_OPENGL_ES3_BIT 0x00000040
#endif

namespace rune_gl {

namespace {

constexpr const char* kLogTag = "RuneGlTextureAndroid";
constexpr uint32_t kSurfaceFlagFlipY = 1u;

using GetProcAddrFn = const void* (*)(const char*);
using RuneGlCreateFn = void* (*)(const char*, const char*, const char*);
using RuneGlDestroyFn = void (*)(void*, GetProcAddrFn);
using RuneGlSetSceneFn = int32_t (*)(void*, const char*);
using RuneGlRenderToSurfaceFn =
    int32_t (*)(void*, uint32_t, uint32_t, uint32_t, GetProcAddrFn);

struct HubSymbols {
  void* handle = nullptr;
  RuneGlCreateFn create = nullptr;
  RuneGlDestroyFn destroy = nullptr;
  RuneGlSetSceneFn set_scene = nullptr;
  RuneGlRenderToSurfaceFn render_to_surface = nullptr;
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
  return static_cast<uint32_t>(value);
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
        desired_height_(options_.height) {}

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
        eglMakeCurrent(egl_display_, pbuffer_surface_, pbuffer_surface_,
                       egl_context_);
      } else {
        eglMakeCurrent(egl_display_, EGL_NO_SURFACE, EGL_NO_SURFACE,
                       EGL_NO_CONTEXT);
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

    for (;;) {
      SurfaceOp surface_op = SurfaceOp::kNone;
      ANativeWindow* next_window = nullptr;
      uint64_t surface_seq = 0;
      std::string scene_to_set;
      bool apply_scene = false;
      bool should_render = false;
      uint32_t target_w = 2;
      uint32_t target_h = 2;

      {
        std::unique_lock<std::mutex> lock(mutex_);
        cv_.wait(lock, [this]() {
          return stopping_ || pending_surface_op_ != SurfaceOp::kNone ||
                 has_pending_scene_ || frame_requested_;
        });

        if (stopping_) {
          break;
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

        should_render = frame_requested_;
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
        if (rc != 0) {
          __android_log_print(ANDROID_LOG_WARN, kLogTag,
                              "rune_gl_set_scene('%s') failed with %d",
                              scene_to_set.c_str(), rc);
        }
      }

      if (!should_render || window_surface_ == EGL_NO_SURFACE ||
          active_window_ == nullptr || rust_renderer_ == nullptr) {
        continue;
      }

      if (eglMakeCurrent(egl_display_, window_surface_, window_surface_,
                         egl_context_) != EGL_TRUE) {
        __android_log_print(ANDROID_LOG_WARN, kLogTag,
                            "eglMakeCurrent (window) failed (0x%04X); detaching",
                            static_cast<unsigned int>(eglGetError()));
        DetachWindowOnRenderThread();
        continue;
      }

      const int32_t rc = hub_.render_to_surface(
          rust_renderer_, target_w, target_h, kSurfaceFlagFlipY,
          &ResolveGlProcAddr);
      if (rc != 0) {
        __android_log_print(ANDROID_LOG_WARN, kLogTag,
                            "rune_gl_render_to_surface failed with %d", rc);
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
  bool has_pending_scene_ = false;
  std::string pending_scene_id_;
};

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
  return reinterpret_cast<jlong>(instance);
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

void NativeRequestFrame(JNIEnv* /*env*/, jobject /*thiz*/, jlong handle) {
  if (handle == 0) {
    return;
  }
  auto* instance = reinterpret_cast<RuneGlTextureAndroid*>(handle);
  instance->RequestFrame();
}

void NativeDispose(JNIEnv* /*env*/, jobject /*thiz*/, jlong handle) {
  if (handle == 0) {
    return;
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
    {"nativeRequestFrame", "(J)V",
     reinterpret_cast<void*>(&NativeRequestFrame)},
    {"nativeDispose", "(J)V", reinterpret_cast<void*>(&NativeDispose)},
};

}  // namespace

}  // namespace rune_gl

extern "C" JNIEXPORT jint JNICALL JNI_OnLoad(JavaVM* vm, void* /*reserved*/) {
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
