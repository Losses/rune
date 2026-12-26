#include <EGL/egl.h>
#include <GLES3/gl3.h>
#include <android/log.h>
#include <android/native_window.h>
#include <android/native_window_jni.h>
#include <jni.h>
#include <pthread.h>

#include <algorithm>
#include <array>
#include <chrono>
#include <cmath>
#include <condition_variable>
#include <cstdint>
#include <cstring>
#include <mutex>
#include <thread>
#include <vector>

#ifndef EGL_OPENGL_ES3_BIT
#define EGL_OPENGL_ES3_BIT 0x00000040
#endif

namespace rune_spectrum {

namespace {

constexpr const char* kLogTag = "RuneSpectrumUnderlay";
constexpr int32_t kMaxBars = 512;
constexpr float kBlurSigma = 12.0f;
constexpr float kGlowOpacity = 0.87f;
constexpr float kSpectrumLerp = 0.2f;
constexpr float kMildSpectrumLerp = 0.08f;
constexpr float kScaleY = 0.9f;
constexpr float kTranslateY = (1.0f - kScaleY) * 100.0f;
constexpr double kReferenceFrameUs = 1000000.0 / 60.0;
constexpr double kMaxDeltaFrames = 6.0;
constexpr float kEnergyEpsilon = 1e-2f;
constexpr auto kIdleTimeout = std::chrono::milliseconds(168);

const char* kVertexShaderSrc = R"GLSL(#version 300 es
precision highp float;
void main() {
  vec2 pos = vec2(
    float((gl_VertexID << 1) & 2),
    float(gl_VertexID & 2)
  );
  gl_Position = vec4(pos * 2.0 - 1.0, 0.0, 1.0);
}
)GLSL";

// Exact GLES 3.0 port of lib/shaders/spectrum_glow.frag.
const char* kFragmentShaderSrc = R"GLSL(#version 300 es
precision highp float;

out vec4 fragColor;

uniform vec4 u_half_heights[128];
uniform vec4 u_color;
uniform vec4 u_params;
uniform vec2 u_bar_window;
// x = surfaceHeightPx, y = dpr, z = overflowX, w = parentHeight
uniform vec4 u_viewport;
// x = scaleY, y = translateY, z = bleedDp
uniform vec3 u_transform;

float erf_approx(float x) {
  float a = abs(x);
  float p = 1.0 + a * (0.278393 + a * (0.230389 + a * (0.000972 + a * 0.078108)));
  float p2 = p * p;
  float y = 1.0 - 1.0 / (p2 * p2);
  return sign(x) * y;
}

vec4 erf_approx4(vec4 x) {
  vec4 a = abs(x);
  vec4 p = 1.0 + a * (0.278393 + a * (0.230389 + a * (0.000972 + a * 0.078108)));
  vec4 p2 = p * p;
  vec4 y = 1.0 - 1.0 / (p2 * p2);
  return sign(x) * y;
}

void main() {
  float surfaceHeightPx = u_viewport.x;
  float dpr = u_viewport.y;
  float overflowX = u_viewport.z;
  float parentHeight = u_viewport.w;

  // Map bottom-up GL pixel coords to top-down FlutterFragCoord().xy in dp,
  // subtracting the upward bleed strip and inverting PlaybackController's
  // Transform (scaleY, translateY).
  float barX = gl_FragCoord.x / dpr;
  float barY = (surfaceHeightPx - gl_FragCoord.y) / dpr - u_transform.z;
  vec2 p = vec2(barX + overflowX, barY / u_transform.x - u_transform.y);

  if (p.y > parentHeight) {
    fragColor = vec4(0.0);
    return;
  }

  float barWidth = u_params.x;
  float count = u_params.y;
  float middle = u_params.z;
  float invSigma = u_params.w;
  float reach = 3.0 / invSigma;
  float invSigmaSqrt2 = invSigma * 0.70710678118;

  float dy = abs(p.y - middle);
  float invBarWidth = 1.0 / barWidth;

  float firstBarF = max(u_bar_window.x, ceil((p.x - reach) * invBarWidth - 0.5));
  float lastBarF = min(u_bar_window.y, floor((p.x + reach) * invBarWidth + 0.5));
  lastBarF = min(lastBarF, count - 1.0);

  float total = 0.0;
  float prevErfX = 0.0;
  float prevEdgeIdx = -1.0;

  if (firstBarF <= lastBarF) {
    int firstChunk = int(floor(firstBarF * 0.25));
    int lastChunk = int(floor(lastBarF * 0.25));
    int firstRun = firstChunk / 8;
    int lastRun = lastChunk / 8;
    float barWidthInvSigmaSqrt2 = barWidth * invSigmaSqrt2;
    vec4 stepInvSigmaSqrt2 = vec4(1.0, 2.0, 3.0, 4.0) * barWidthInvSigmaSqrt2;
    float minBarHeight = max(0.0, dy - reach);

    for (int run = 0; run < 16; run++) {
      if (run < firstRun) {
        continue;
      }
      if (run > lastRun) {
        break;
      }

      for (int entry = 0; entry < 8; entry++) {
        int chunk = run * 8 + entry;
        if (chunk < firstChunk) {
          continue;
        }
        if (chunk > lastChunk) {
          break;
        }

        vec4 h = u_half_heights[run * 8 + entry];
        float maxH = max(max(h.x, h.y), max(h.z, h.w));
        if (maxH <= minBarHeight) {
          continue;
        }

        float first = 4.0 * float(chunk);
        vec4 idx = vec4(first, first + 1.0, first + 2.0, first + 3.0);
        vec4 mask = step(vec4(firstBarF), idx) * step(idx, vec4(lastBarF));
        mask *= step(vec4(dy), h + reach) * vec4(greaterThan(h, vec4(0.0)));
        if (max(max(mask.x, mask.y), max(mask.z, mask.w)) <= 0.0) {
          continue;
        }

        float e0 = ((first - 0.5) * barWidth - p.x) * invSigmaSqrt2;
        float leftErf0 = (prevEdgeIdx == first) ? prevErfX : erf_approx(e0);
        vec4 rightErf = erf_approx4(e0 + stepInvSigmaSqrt2);
        vec4 leftErf = vec4(leftErf0, rightErf.xyz);
        prevErfX = rightErf.w;
        prevEdgeIdx = first + 4.0;

        vec4 across = rightErf - leftErf;
        vec4 along = erf_approx4((h - dy) * invSigmaSqrt2) -
                     erf_approx4((-h - dy) * invSigmaSqrt2);
        total += dot(across * mask, along);
      }
    }
  }

  float alpha = clamp(total * (0.25 * u_color.a), 0.0, 1.0);
  fragColor = vec4(u_color.rgb * alpha, alpha);
}
)GLSL";

struct RgbaColor {
  float r = 0.0f;
  float g = 0.0f;
  float b = 0.0f;
  float a = 1.0f;
};

RgbaColor UnpackArgb(uint32_t argb) {
  return RgbaColor{
      static_cast<float>((argb >> 16) & 0xFFu) / 255.0f,
      static_cast<float>((argb >> 8) & 0xFFu) / 255.0f,
      static_cast<float>(argb & 0xFFu) / 255.0f,
      static_cast<float>((argb >> 24) & 0xFFu) / 255.0f,
  };
}

double SpectrumStep(double base_step, double frames_at_60hz) {
  if (frames_at_60hz == 1.0) {
    return base_step;
  }
  return 1.0 - std::pow(1.0 - base_step, frames_at_60hz);
}

GLuint CompileShader(GLenum type, const char* src) {
  GLuint shader = glCreateShader(type);
  if (shader == 0) {
    return 0;
  }
  glShaderSource(shader, 1, &src, nullptr);
  glCompileShader(shader);
  GLint ok = 0;
  glGetShaderiv(shader, GL_COMPILE_STATUS, &ok);
  if (ok != GL_TRUE) {
    char log_buf[512];
    GLsizei len = 0;
    glGetShaderInfoLog(shader, sizeof(log_buf), &len, log_buf);
    __android_log_print(ANDROID_LOG_ERROR, kLogTag,
                        "Shader compile failed: %s", log_buf);
    glDeleteShader(shader);
    return 0;
  }
  return shader;
}

class SpectrumUnderlayRenderer {
 public:
  SpectrumUnderlayRenderer() = default;

  ~SpectrumUnderlayRenderer() { Shutdown(); }

  void EnsureThreadStarted() {
    std::lock_guard<std::mutex> lock(mutex_);
    if (!thread_started_) {
      stopping_ = false;
      thread_started_ = true;
      thread_ = std::thread(&SpectrumUnderlayRenderer::ThreadMain, this);
    }
  }

  void AttachSurface(ANativeWindow* window, int32_t width_px,
                     int32_t height_px) {
    EnsureThreadStarted();
    std::unique_lock<std::mutex> lock(mutex_);
    if (pending_window_ != nullptr) {
      ANativeWindow_release(pending_window_);
      pending_window_ = nullptr;
    }
    pending_window_ = window;
    pending_surface_op_ = SurfaceOp::kAttach;
    if (width_px > 0) {
      width_px_ = width_px;
    }
    if (height_px > 0) {
      height_px_ = height_px;
    }
    dirty_ = true;
    const uint64_t seq = ++surface_op_seq_;
    cv_.notify_one();
    cv_done_.wait(lock, [this, seq]() {
      return surface_op_done_seq_ >= seq || stopping_;
    });
  }

  void DetachSurface() {
    std::unique_lock<std::mutex> lock(mutex_);
    if (!thread_started_) {
      return;
    }
    if (pending_window_ != nullptr) {
      ANativeWindow_release(pending_window_);
      pending_window_ = nullptr;
    }
    pending_surface_op_ = SurfaceOp::kDetach;
    const uint64_t seq = ++surface_op_seq_;
    cv_.notify_one();
    cv_done_.wait(lock, [this, seq]() {
      return surface_op_done_seq_ >= seq || stopping_;
    });
  }

  void Configure(int32_t width_px, int32_t height_px, float dpr,
                 uint32_t bg_argb, uint32_t glow_argb, int32_t target_fps,
                 bool active, bool mild, float parent_width_dp,
                 float parent_height_dp, float bleed_dp) {
    EnsureThreadStarted();
    {
      std::lock_guard<std::mutex> lock(mutex_);
      if (width_px > 0) width_px_ = width_px;
      if (height_px > 0) height_px_ = height_px;
      if (dpr > 0.0f) dpr_ = dpr;
      bg_color_ = UnpackArgb(bg_argb);
      glow_color_ = UnpackArgb(glow_argb);
      target_fps_ = (target_fps > 0 && target_fps <= 30) ? 30 : 60;
      active_ = active;
      mild_ = mild;
      if (parent_width_dp > 0.0f) parent_width_dp_ = parent_width_dp;
      if (parent_height_dp > 0.0f) parent_height_dp_ = parent_height_dp;
      bleed_dp_ = bleed_dp > 0.0f ? bleed_dp : 0.0f;
      dirty_ = true;
    }
    cv_.notify_one();
  }

  void PushFft(const float* data, int32_t len, bool mild) {
    if (data == nullptr || len <= 0) {
      return;
    }
    const int32_t count = std::min(len, kMaxBars);
    const auto now = std::chrono::steady_clock::now();
    bool wake = false;
    {
      std::lock_guard<std::mutex> lock(mutex_);
      if (!thread_started_ || !active_) {
        return;
      }
      mild_ = mild;
      target_count_ = count;
      if (mild) {
        for (int32_t i = 0; i < count; ++i) {
          target_fft_[i] = std::tanh(data[i]);
        }
      } else {
        std::memcpy(target_fft_.data(), data,
                    static_cast<size_t>(count) * sizeof(float));
      }
      has_data_ = true;
      if (idle_flat_) {
        idle_flat_ = false;
        dirty_ = true;
        wake = true;
      }
      last_data_time_ = now;
    }
    if (wake) {
      cv_.notify_one();
    }
  }

  void Shutdown() {
    {
      std::lock_guard<std::mutex> lock(mutex_);
      if (!thread_started_) {
        return;
      }
      stopping_ = true;
      if (pending_window_ != nullptr) {
        ANativeWindow_release(pending_window_);
        pending_window_ = nullptr;
      }
      pending_surface_op_ = SurfaceOp::kNone;
    }
    cv_.notify_all();
    if (thread_.joinable()) {
      thread_.join();
    }
    std::lock_guard<std::mutex> lock(mutex_);
    thread_started_ = false;
    stopping_ = false;
  }

 private:
  enum class SurfaceOp {
    kNone,
    kAttach,
    kDetach,
  };

  bool InitEglAndProgram() {
    egl_display_ = eglGetDisplay(EGL_DEFAULT_DISPLAY);
    if (egl_display_ == EGL_NO_DISPLAY) {
      __android_log_print(ANDROID_LOG_ERROR, kLogTag,
                          "eglGetDisplay failed (0x%04X)",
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
        EGL_SURFACE_TYPE, EGL_WINDOW_BIT,
        EGL_RENDERABLE_TYPE, EGL_OPENGL_ES3_BIT,
        EGL_RED_SIZE, 8,
        EGL_GREEN_SIZE, 8,
        EGL_BLUE_SIZE, 8,
        EGL_ALPHA_SIZE, 8,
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

    const EGLint ctx_attribs[] = {
        EGL_CONTEXT_CLIENT_VERSION, 3,
        EGL_NONE,
    };
    egl_context_ = eglCreateContext(egl_display_, egl_config_, EGL_NO_CONTEXT,
                                    ctx_attribs);
    if (egl_context_ == EGL_NO_CONTEXT) {
      __android_log_print(ANDROID_LOG_ERROR, kLogTag,
                          "eglCreateContext (ES3) failed (0x%04X)",
                          static_cast<unsigned int>(eglGetError()));
      return false;
    }
    return true;
  }

  bool InitGlObjects() {
    if (program_ != 0) {
      return true;
    }
    GLuint vs = CompileShader(GL_VERTEX_SHADER, kVertexShaderSrc);
    if (vs == 0) return false;
    GLuint fs = CompileShader(GL_FRAGMENT_SHADER, kFragmentShaderSrc);
    if (fs == 0) {
      glDeleteShader(vs);
      return false;
    }
    GLuint prog = glCreateProgram();
    glAttachShader(prog, vs);
    glAttachShader(prog, fs);
    glLinkProgram(prog);
    glDeleteShader(vs);
    glDeleteShader(fs);

    GLint linked = 0;
    glGetProgramiv(prog, GL_LINK_STATUS, &linked);
    if (linked != GL_TRUE) {
      char log_buf[512];
      GLsizei len = 0;
      glGetProgramInfoLog(prog, sizeof(log_buf), &len, log_buf);
      __android_log_print(ANDROID_LOG_ERROR, kLogTag,
                          "Program link failed: %s", log_buf);
      glDeleteProgram(prog);
      return false;
    }

    program_ = prog;
    u_half_heights_loc_ = glGetUniformLocation(program_, "u_half_heights");
    u_color_loc_ = glGetUniformLocation(program_, "u_color");
    u_params_loc_ = glGetUniformLocation(program_, "u_params");
    u_bar_window_loc_ = glGetUniformLocation(program_, "u_bar_window");
    u_viewport_loc_ = glGetUniformLocation(program_, "u_viewport");
    u_transform_loc_ = glGetUniformLocation(program_, "u_transform");

    glGenVertexArrays(1, &vao_);
    return true;
  }

  void DestroyGlObjects() {
    if (vao_ != 0) {
      glDeleteVertexArrays(1, &vao_);
      vao_ = 0;
    }
    if (program_ != 0) {
      glDeleteProgram(program_);
      program_ = 0;
    }
  }

  void DetachWindowOnThread() {
    if (egl_display_ != EGL_NO_DISPLAY) {
      if (window_surface_ != EGL_NO_SURFACE && egl_context_ != EGL_NO_CONTEXT) {
        if (eglMakeCurrent(egl_display_, window_surface_, window_surface_,
                           egl_context_) == EGL_TRUE) {
          DestroyGlObjects();
        }
      }
      eglMakeCurrent(egl_display_, EGL_NO_SURFACE, EGL_NO_SURFACE,
                     EGL_NO_CONTEXT);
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

  bool AttachWindowOnThread(ANativeWindow* window) {
    DetachWindowOnThread();
    if (window == nullptr) {
      return true;
    }
    if (egl_display_ == EGL_NO_DISPLAY) {
      if (!InitEglAndProgram()) {
        ANativeWindow_release(window);
        return false;
      }
    }
    EGLSurface surf =
        eglCreateWindowSurface(egl_display_, egl_config_, window, nullptr);
    if (surf == EGL_NO_SURFACE) {
      __android_log_print(ANDROID_LOG_ERROR, kLogTag,
                          "eglCreateWindowSurface failed (0x%04X)",
                          static_cast<unsigned int>(eglGetError()));
      ANativeWindow_release(window);
      return false;
    }
    if (eglMakeCurrent(egl_display_, surf, surf, egl_context_) != EGL_TRUE) {
      __android_log_print(ANDROID_LOG_ERROR, kLogTag,
                          "eglMakeCurrent failed (0x%04X)",
                          static_cast<unsigned int>(eglGetError()));
      eglDestroySurface(egl_display_, surf);
      ANativeWindow_release(window);
      return false;
    }
    eglSwapInterval(egl_display_, 1);
    active_window_ = window;
    window_surface_ = surf;
    if (!InitGlObjects()) {
      return false;
    }
    return true;
  }

  void RenderFrame(int32_t width_px, int32_t height_px, float dpr,
                   RgbaColor bg, RgbaColor glow, float parent_width_dp,
                   float parent_height_dp, float bleed_dp, int32_t count) {
    if (window_surface_ == EGL_NO_SURFACE || program_ == 0 || width_px <= 0 ||
        height_px <= 0) {
      return;
    }

    glViewport(0, 0, width_px, height_px);
    glDisable(GL_SCISSOR_TEST);
    glClearColor(bg.r, bg.g, bg.b, bg.a);
    glClear(GL_COLOR_BUFFER_BIT);

    if (count > 0) {
      const float half_size_height = parent_height_dp;
      const float bar_width = parent_width_dp / static_cast<float>(count);
      const float viewport_width_dp = static_cast<float>(width_px) / dpr;
      const float overflow_x =
          (parent_width_dp > viewport_width_dp)
              ? (parent_width_dp - viewport_width_dp) * 0.5f
              : 0.0f;
      const float reach = 3.0f * kBlurSigma;

      int32_t first_visible = static_cast<int32_t>(
          std::floor((overflow_x - reach) / bar_width - 0.5f));
      int32_t last_visible = static_cast<int32_t>(
          std::ceil((overflow_x + viewport_width_dp + reach) / bar_width +
                    0.5f));
      first_visible = std::max<int32_t>(0, first_visible);
      last_visible = std::min<int32_t>(count - 1, last_visible);

      float tallest = 0.0f;
      int32_t min_active = -1;
      int32_t max_active = -1;
      for (int32_t i = first_visible; i <= last_visible; ++i) {
        const float hh = std::abs(current_bars_[i] * half_size_height);
        half_heights_[i] = hh;
        if (hh > 0.0f) {
          if (hh > tallest) tallest = hh;
          if (min_active < 0) min_active = i;
          max_active = i;
        }
      }
      if (min_active >= 0 && tallest > 0.0f) {
        glEnable(GL_BLEND);
        glBlendFunc(GL_ONE, GL_ONE_MINUS_SRC_ALPHA);
        glUseProgram(program_);
        glBindVertexArray(vao_);

        glUniform4fv(u_half_heights_loc_, 128, half_heights_.data());
        glUniform4f(u_color_loc_, glow.r, glow.g, glow.b,
                    glow.a * kGlowOpacity);
        glUniform4f(u_params_loc_, bar_width, static_cast<float>(count),
                    half_size_height, 1.0f / kBlurSigma);
        glUniform2f(u_bar_window_loc_, static_cast<float>(min_active),
                    static_cast<float>(max_active));
        glUniform4f(u_viewport_loc_, static_cast<float>(height_px), dpr,
                    overflow_x, parent_height_dp);
        glUniform3f(u_transform_loc_, kScaleY, kTranslateY, bleed_dp);

        glDrawArrays(GL_TRIANGLES, 0, 3);
        glDisable(GL_BLEND);
      }
    }

    if (eglSwapBuffers(egl_display_, window_surface_) != EGL_TRUE) {
      const EGLint err = eglGetError();
      __android_log_print(ANDROID_LOG_WARN, kLogTag,
                          "eglSwapBuffers failed (0x%04X)",
                          static_cast<unsigned int>(err));
      if (err == EGL_BAD_SURFACE || err == EGL_BAD_NATIVE_WINDOW ||
          err == EGL_CONTEXT_LOST) {
        DetachWindowOnThread();
      }
    }
  }

  void ThreadMain() {
    pthread_setname_np(pthread_self(), "rune-spectrum");
    auto last_render_time = std::chrono::steady_clock::now();
    auto next_tick = last_render_time;
    bool has_prev_render = false;

    for (;;) {
      SurfaceOp surface_op = SurfaceOp::kNone;
      ANativeWindow* next_window = nullptr;
      uint64_t surface_seq = 0;
      int32_t width_px = 0;
      int32_t height_px = 0;
      float dpr = 1.0f;
      RgbaColor bg{};
      RgbaColor glow{};
      int32_t target_fps = 60;
      bool active = false;
      bool mild = false;
      float parent_width_dp = 0.0f;
      float parent_height_dp = 80.0f;
      float bleed_dp = 0.0f;
      bool do_render = false;
      bool do_smooth = false;
      int32_t count = 0;
      double frames_at_60 = 1.0;

      {
        std::unique_lock<std::mutex> lock(mutex_);
        auto should_wake = [this]() {
          return stopping_ || pending_surface_op_ != SurfaceOp::kNone ||
                 dirty_;
        };
        const bool animating = active_ && window_surface_ != EGL_NO_SURFACE &&
                               !idle_flat_;
        if (animating) {
          cv_.wait_until(lock, next_tick, should_wake);
        } else {
          cv_.wait(lock, should_wake);
        }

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

        width_px = width_px_;
        height_px = height_px_;
        dpr = dpr_;
        bg = bg_color_;
        glow = glow_color_;
        target_fps = target_fps_;
        active = active_;
        mild = mild_;
        parent_width_dp = parent_width_dp_;
        parent_height_dp = parent_height_dp_;
        bleed_dp = bleed_dp_;
        count = target_count_;

        if (dirty_) {
          dirty_ = false;
          do_render = true;
        }
      }

      if (surface_op == SurfaceOp::kDetach) {
        DetachWindowOnThread();
        has_prev_render = false;
        {
          std::lock_guard<std::mutex> lock(mutex_);
          if (surface_seq > surface_op_done_seq_) {
            surface_op_done_seq_ = surface_seq;
          }
        }
        cv_done_.notify_all();
        continue;
      }
      if (surface_op == SurfaceOp::kAttach) {
        AttachWindowOnThread(next_window);
        has_prev_render = false;
        {
          std::lock_guard<std::mutex> lock(mutex_);
          if (surface_seq > surface_op_done_seq_) {
            surface_op_done_seq_ = surface_seq;
          }
        }
        cv_done_.notify_all();
        do_render = true;
      }

      if (!active || window_surface_ == EGL_NO_SURFACE) {
        continue;
      }

      const auto now = std::chrono::steady_clock::now();
      const auto frame_period =
          std::chrono::microseconds(target_fps <= 30 ? 33333 : 16667);

      if (!has_prev_render) {
        frames_at_60 = 1.0;
      } else {
        const double elapsed_us = static_cast<double>(
            std::chrono::duration_cast<std::chrono::microseconds>(
                now - last_render_time)
                .count());
        frames_at_60 =
            std::clamp(elapsed_us / kReferenceFrameUs, 0.0, kMaxDeltaFrames);
      }

      bool became_flat = false;
      {
        std::lock_guard<std::mutex> lock(mutex_);
        if (!idle_flat_ && target_count_ > 0) {
          do_smooth = true;
          count = target_count_;
          if (now - last_data_time_ > kIdleTimeout) {
            bool has_energy = false;
            for (int32_t i = 0; i < count; ++i) {
              if (std::abs(current_bars_[i]) >= kEnergyEpsilon) {
                has_energy = true;
                break;
              }
            }
            if (!has_data_ && !has_energy) {
              current_bars_.fill(0.0f);
              half_heights_.fill(0.0f);
              idle_flat_ = true;
              became_flat = true;
              do_smooth = false;
              do_render = true;
            } else {
              target_fft_.fill(0.0f);
              has_data_ = false;
            }
          }

          if (do_smooth) {
            const float step = static_cast<float>(
                SpectrumStep(mild ? kMildSpectrumLerp : kSpectrumLerp,
                             frames_at_60));
            bool changed = false;
            for (int32_t i = 0; i < count; ++i) {
              const float prev = current_bars_[i];
              const float next = prev + (target_fft_[i] - prev) * step;
              if (next != prev) {
                current_bars_[i] = next;
                changed = true;
              }
            }
            if (changed) {
              do_render = true;
            }
          }
        }
      }

      if (do_render) {
        const float eff_parent_w =
            (parent_width_dp > 0.0f)
                ? parent_width_dp
                : (dpr > 0.0f ? static_cast<float>(width_px) / dpr : 0.0f);
        RenderFrame(width_px, height_px, dpr, bg, glow, eff_parent_w,
                    parent_height_dp, bleed_dp, became_flat ? 0 : count);
        last_render_time = now;
        has_prev_render = true;
        next_tick = now + frame_period;
      } else {
        next_tick = now + frame_period;
      }
    }

    DetachWindowOnThread();
    if (egl_display_ != EGL_NO_DISPLAY) {
      if (egl_context_ != EGL_NO_CONTEXT) {
        eglDestroyContext(egl_display_, egl_context_);
        egl_context_ = EGL_NO_CONTEXT;
      }
      egl_display_ = EGL_NO_DISPLAY;
    }
    eglReleaseThread();
  }

  std::mutex mutex_;
  std::condition_variable cv_;
  std::condition_variable cv_done_;
  std::thread thread_;

  bool thread_started_ = false;
  bool stopping_ = false;

  SurfaceOp pending_surface_op_ = SurfaceOp::kNone;
  ANativeWindow* pending_window_ = nullptr;
  uint64_t surface_op_seq_ = 0;
  uint64_t surface_op_done_seq_ = 0;

  EGLDisplay egl_display_ = EGL_NO_DISPLAY;
  EGLConfig egl_config_ = nullptr;
  EGLContext egl_context_ = EGL_NO_CONTEXT;
  EGLSurface window_surface_ = EGL_NO_SURFACE;
  ANativeWindow* active_window_ = nullptr;

  GLuint program_ = 0;
  GLuint vao_ = 0;
  GLint u_half_heights_loc_ = -1;
  GLint u_color_loc_ = -1;
  GLint u_params_loc_ = -1;
  GLint u_bar_window_loc_ = -1;
  GLint u_viewport_loc_ = -1;
  GLint u_transform_loc_ = -1;

  int32_t width_px_ = 0;
  int32_t height_px_ = 0;
  float dpr_ = 1.0f;
  float parent_width_dp_ = 0.0f;
  float parent_height_dp_ = 80.0f;
  float bleed_dp_ = 0.0f;
  RgbaColor bg_color_{};
  RgbaColor glow_color_{};
  int32_t target_fps_ = 60;
  bool active_ = false;
  bool mild_ = false;
  bool dirty_ = false;

  std::array<float, kMaxBars> target_fft_{};
  std::array<float, kMaxBars> current_bars_{};
  std::array<float, kMaxBars> half_heights_{};
  int32_t target_count_ = 0;
  bool has_data_ = false;
  bool idle_flat_ = true;
  std::chrono::steady_clock::time_point last_data_time_{};
};

SpectrumUnderlayRenderer& GetRenderer() {
  static SpectrumUnderlayRenderer instance;
  return instance;
}

}  // namespace

}  // namespace rune_spectrum

extern "C" __attribute__((visibility("default"))) void
rune_gl_android_spectrum_push_fft(const float* data, int32_t len,
                                  int32_t mild) {
  rune_spectrum::GetRenderer().PushFft(data, len, mild != 0);
}

extern "C" JNIEXPORT void JNICALL
Java_ci_not_rune_SpectrumUnderlayController_nativeAttachSurface(
    JNIEnv* env, jclass /*clazz*/, jobject surface, jint width_px,
    jint height_px) {
  if (surface == nullptr) {
    return;
  }
  ANativeWindow* window = ANativeWindow_fromSurface(env, surface);
  if (window == nullptr) {
    return;
  }
  rune_spectrum::GetRenderer().AttachSurface(window, width_px, height_px);
}

extern "C" JNIEXPORT void JNICALL
Java_ci_not_rune_SpectrumUnderlayController_nativeDetachSurface(
    JNIEnv* /*env*/, jclass /*clazz*/) {
  rune_spectrum::GetRenderer().DetachSurface();
}

extern "C" JNIEXPORT void JNICALL
Java_ci_not_rune_SpectrumUnderlayController_nativeConfigure(
    JNIEnv* /*env*/, jclass /*clazz*/, jint width_px, jint height_px,
    jfloat dpr, jint bg_argb, jint glow_argb, jint target_fps,
    jboolean active, jboolean mild, jfloat parent_width_dp,
    jfloat parent_height_dp, jfloat bleed_dp) {
  rune_spectrum::GetRenderer().Configure(
      width_px, height_px, dpr, static_cast<uint32_t>(bg_argb),
      static_cast<uint32_t>(glow_argb), target_fps, active == JNI_TRUE,
      mild == JNI_TRUE, parent_width_dp, parent_height_dp, bleed_dp);
}
