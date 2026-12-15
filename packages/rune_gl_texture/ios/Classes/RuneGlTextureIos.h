#ifndef RUNE_GL_TEXTURE_IOS_H_
#define RUNE_GL_TEXTURE_IOS_H_

#ifndef GLES_SILENCE_DEPRECATION
#define GLES_SILENCE_DEPRECATION 1
#endif

#import <CoreVideo/CoreVideo.h>
#import <OpenGLES/EAGL.h>
#import <OpenGLES/ES3/gl.h>

#include <condition_variable>
#include <cstdint>
#include <functional>
#include <memory>
#include <mutex>
#include <string>
#include <thread>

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

// Owns a dedicated OpenGL ES 3.0 EAGL context on a background render thread
// and renders Rune visualizer scenes into double-buffered IOSurface-backed
// CVPixelBuffers for zero-copy FlutterTexture presentation.
class RuneGlTextureIos : public std::enable_shared_from_this<RuneGlTextureIos> {
 public:
  using FrameAvailableCallback = std::function<void()>;

  static std::shared_ptr<RuneGlTextureIos> Create(const CreateOptions& options,
                                                  CreateError* error_out);

  ~RuneGlTextureIos();

  RuneGlTextureIos(const RuneGlTextureIos&) = delete;
  RuneGlTextureIos& operator=(const RuneGlTextureIos&) = delete;

  // Sets the callback invoked whenever a freshly rendered frame has been
  // flushed and promoted to the front slot.
  void SetFrameAvailableCallback(FrameAvailableCallback callback);

  void Resize(uint32_t width, uint32_t height);
  bool SetScene(const std::string& scene_id, std::string* error_out);
  void RequestFrame();

  // iOS terminates apps that submit GL commands while in the background.
  // Suspending blocks until the render thread has finished its current frame
  // and drained the GL pipeline; no GL work runs until Resume(), and a
  // Dispose() while suspended releases memory without issuing GL commands.
  void Suspend();
  void Resume();

  void Dispose();

  // Returns a retained CVPixelBufferRef for Flutter's raster thread (caller
  // releases via CVPixelBufferRelease), or nullptr if no frame is ready yet
  // or the texture has been disposed.
  CVPixelBufferRef CopyPixelBuffer();

 private:
  using GetProcAddrFn = const void* (*)(const char*);
  using RuneGlCreateFn = void* (*)(const char*, const char*, const char*);
  using RuneGlDestroyFn = void (*)(void*, GetProcAddrFn);
  using RuneGlSetSceneFn = int32_t (*)(void*, const char*);
  using RuneGlRenderToFboFn = int32_t (*)(void*,
                                          uint32_t,
                                          uint32_t,
                                          uint32_t,
                                          uint32_t,
                                          GetProcAddrFn);

  struct HubSymbols {
    void* handle = nullptr;
    bool owns_handle = false;
    RuneGlCreateFn create = nullptr;
    RuneGlDestroyFn destroy = nullptr;
    RuneGlSetSceneFn set_scene = nullptr;
    RuneGlRenderToFboFn render_to_fbo = nullptr;
  };

  struct SurfaceSlot {
    CVPixelBufferRef pixel_buffer = nullptr;
    CVOpenGLESTextureRef cv_texture = nullptr;
    GLuint fbo = 0;
    uint32_t width = 0;
    uint32_t height = 0;
  };

  explicit RuneGlTextureIos(CreateOptions options);

  bool StartAndWaitForInit(CreateError* error_out);
  bool LoadHubSymbols(CreateError* error_out);
  void UnloadHubSymbols();

  bool CreateEaglContext(CreateError* error_out);
  bool CreateSurfaceSlot(uint32_t width,
                         uint32_t height,
                         std::unique_ptr<SurfaceSlot>* out_slot,
                         std::string* error_out);
  // With gl_allowed false only memory is released and no GL command is issued.
  void DestroySurfaceSlotOnRenderThread(std::unique_ptr<SurfaceSlot>& slot,
                                        bool gl_allowed);

  bool InitializeOnRenderThread(CreateError* error_out);
  void ShutdownOnRenderThread(bool gl_allowed);
  void RenderThreadMain();

  static const void* ResolveGlProcAddr(const char* name);

  CreateOptions options_;

  HubSymbols hub_{};
  void* rust_renderer_ = nullptr;
  EAGLContext* eagl_ctx_ = nil;
  CVOpenGLESTextureCacheRef texture_cache_ = nullptr;

  std::thread render_thread_;

  // Protects lifecycle, resize, scene, suspension and frame request state.
  std::mutex mutex_;
  std::condition_variable cv_;
  bool init_done_ = false;
  bool init_ok_ = false;
  CreateError init_error_;
  bool stopping_ = false;
  bool disposed_ = false;
  bool suspend_requested_ = false;
  bool suspend_acked_ = false;

  uint32_t desired_width_ = 2;
  uint32_t desired_height_ = 2;
  bool resize_pending_ = false;
  bool frame_requested_ = false;
  bool has_pending_scene_ = false;
  std::string pending_scene_id_;

  // Protects front-buffer swap and CopyPixelBuffer() reads from Flutter's
  // raster thread so CopyPixelBuffer() never blocks on GL rendering.
  std::mutex front_mutex_;
  std::unique_ptr<SurfaceSlot> slots_[2];
  int front_index_ = 0;
  bool has_rendered_frame_ = false;
  bool front_disposed_ = false;
  FrameAvailableCallback frame_available_cb_;
};

}  // namespace rune_gl

#endif  // RUNE_GL_TEXTURE_IOS_H_
