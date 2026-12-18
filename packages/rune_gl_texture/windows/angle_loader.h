#ifndef RUNE_GL_TEXTURE_WINDOWS_ANGLE_LOADER_H_
#define RUNE_GL_TEXTURE_WINDOWS_ANGLE_LOADER_H_

#ifndef NOMINMAX
#define NOMINMAX
#endif
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#include <windows.h>

#include <cstddef>
#include <cstdint>
#include <string>

namespace rune_gl {

// Self-contained Khronos EGL 1.5 and ANGLE extension declarations so the
// plugin compiles cleanly without bundling external ANGLE header trees.
using EGLBoolean = unsigned int;
using EGLenum = unsigned int;
using EGLint = int32_t;
using EGLAttrib = intptr_t;
using EGLDisplay = void*;
using EGLConfig = void*;
using EGLSurface = void*;
using EGLContext = void*;
using EGLClientBuffer = void*;
using EGLDeviceEXT = void*;
using EGLNativeDisplayType = HDC;
using EGLsizeiANDROID = intptr_t;

using EGLSetBlobFuncANDROID = void(__stdcall*)(const void* key,
                                               EGLsizeiANDROID keySize,
                                               const void* value,
                                               EGLsizeiANDROID valueSize);
using EGLGetBlobFuncANDROID = EGLsizeiANDROID(__stdcall*)(
    const void* key,
    EGLsizeiANDROID keySize,
    void* value,
    EGLsizeiANDROID valueSize);

constexpr EGLBoolean kEglFalse = 0;
constexpr EGLBoolean kEglTrue = 1;
constexpr EGLDisplay kEglNoDisplay = nullptr;
constexpr EGLSurface kEglNoSurface = nullptr;
constexpr EGLContext kEglNoContext = nullptr;
constexpr EGLDeviceEXT kEglNoDeviceExt = nullptr;
constexpr EGLNativeDisplayType kEglDefaultDisplay = nullptr;

constexpr EGLint kEglSuccess = 0x3000;
constexpr EGLint kEglNone = 0x3038;
constexpr EGLint kEglRedSize = 0x3024;
constexpr EGLint kEglGreenSize = 0x3023;
constexpr EGLint kEglBlueSize = 0x3022;
constexpr EGLint kEglAlphaSize = 0x3021;
constexpr EGLint kEglSurfaceType = 0x3033;
constexpr EGLint kEglBindToTextureRgba = 0x303A;
constexpr EGLint kEglPbufferBit = 0x0001;
constexpr EGLint kEglRenderableType = 0x3040;
constexpr EGLint kEglOpenglEs3Bit = 0x00000040;
constexpr EGLint kEglWidth = 0x3057;
constexpr EGLint kEglHeight = 0x3056;
constexpr EGLint kEglTextureFormat = 0x3080;
constexpr EGLint kEglTextureTarget = 0x3081;
constexpr EGLint kEglTextureRgba = 0x305E;
constexpr EGLint kEglTexture2D = 0x305F;
constexpr EGLint kEglContextMajorVersion = 0x3098;
constexpr EGLint kEglContextMinorVersion = 0x30FB;
constexpr EGLint kEglExtensions = 0x3055;

// EGL_EXT_platform_device + EGL_ANGLE_device_creation_d3d11
constexpr EGLenum kEglPlatformDeviceExt = 0x313F;
constexpr EGLint kEglD3d11DeviceAngle = 0x33A1;

// EGL_ANGLE_platform_angle + EGL_ANGLE_platform_angle_d3d / vulkan
constexpr EGLenum kEglPlatformAngleAngle = 0x3202;
constexpr EGLint kEglPlatformAngleTypeAngle = 0x3203;
constexpr EGLint kEglPlatformAngleTypeD3D11Angle = 0x3208;
constexpr EGLint kEglPlatformAngleTypeVulkanAngle = 0x3450;

// EGL_ANGLE_surface_d3d_texture_2d_share_handle
constexpr EGLenum kEglD3DTexture2DShareHandleAngle = 0x3200;

// GL string query tokens for diagnostics.
constexpr unsigned int kGlVendor = 0x1F00;
constexpr unsigned int kGlRenderer = 0x1F01;
constexpr unsigned int kGlVersion = 0x1F02;

// GLES 3.0 sync objects for cross-API synchronization (ANGLE Vulkan -> D3D11).
using GLsync = struct __GLsync*;
using GLenum = unsigned int;
using GLbitfield = unsigned int;
using GLuint64 = uint64_t;
constexpr GLenum kGlSyncGpuCommandsComplete = 0x9117;
constexpr GLbitfield kGlSyncFlushCommandsBit = 0x00000001;
constexpr GLenum kGlAlreadySignaled = 0x911A;
constexpr GLenum kGlConditionSatisfied = 0x911C;

using PFNEGLCREATEDEVICEANGLEPROC = EGLDeviceEXT(__stdcall*)(EGLint,
                                                             void*,
                                                             const EGLAttrib*);
using PFNEGLRELEASEDEVICEANGLEPROC = EGLBoolean(__stdcall*)(EGLDeviceEXT);

using PfnEglGetDisplay = EGLDisplay(__stdcall*)(EGLNativeDisplayType);
using PfnEglGetPlatformDisplayExt = EGLDisplay(__stdcall*)(EGLenum,
                                                           void*,
                                                           const EGLint*);
using PfnEglInitialize = EGLBoolean(__stdcall*)(EGLDisplay, EGLint*, EGLint*);
using PfnEglTerminate = EGLBoolean(__stdcall*)(EGLDisplay);
using PfnEglChooseConfig = EGLBoolean(__stdcall*)(EGLDisplay,
                                                  const EGLint*,
                                                  EGLConfig*,
                                                  EGLint,
                                                  EGLint*);
using PfnEglCreateContext = EGLContext(__stdcall*)(EGLDisplay,
                                                   EGLConfig,
                                                   EGLContext,
                                                   const EGLint*);
using PfnEglDestroyContext = EGLBoolean(__stdcall*)(EGLDisplay, EGLContext);
using PfnEglCreatePbufferFromClientBuffer =
    EGLSurface(__stdcall*)(EGLDisplay,
                           EGLenum,
                           EGLClientBuffer,
                           EGLConfig,
                           const EGLint*);
using PfnEglDestroySurface = EGLBoolean(__stdcall*)(EGLDisplay, EGLSurface);
using PfnEglMakeCurrent = EGLBoolean(__stdcall*)(EGLDisplay,
                                                 EGLSurface,
                                                 EGLSurface,
                                                 EGLContext);
using PfnEglGetError = EGLint(__stdcall*)();
using PfnEglGetProcAddress = void*(__stdcall*)(const char*);
using PfnEglQueryString = const char*(__stdcall*)(EGLDisplay, EGLint);
using PfnEglReleaseThread = EGLBoolean(__stdcall*)();
using PfnEglSetBlobCacheFuncsAndroid = void(__stdcall*)(EGLDisplay,
                                                        EGLSetBlobFuncANDROID,
                                                        EGLGetBlobFuncANDROID);
using PfnGlFlush = void(__stdcall*)();
using PfnGlFinish = void(__stdcall*)();
using PfnGlGetString = const unsigned char*(__stdcall*)(unsigned int);
using PfnGlFenceSync = GLsync(__stdcall*)(GLenum, GLbitfield);
using PfnGlClientWaitSync = GLenum(__stdcall*)(GLsync, GLbitfield, GLuint64);
using PfnGlDeleteSync = void(__stdcall*)(GLsync);

// Dynamically loads ANGLE (`libEGL.dll` + `libGLESv2.dll`) and provides
// an on-disk `EGL_ANDROID_blob_cache` for compiled DXBC shaders.
class AngleLoader {
 public:
  AngleLoader() = default;
  ~AngleLoader();

  AngleLoader(const AngleLoader&) = delete;
  AngleLoader& operator=(const AngleLoader&) = delete;

  bool Load(std::string* error_out);
  void Unload();

  bool IsLoaded() const { return egl_module_ != nullptr && gles_module_ != nullptr; }

  // Resolves an OpenGL ES entry point for `visualizer-gl` (`GetProcAddrFn`).
  const void* ResolveGlProc(const char* name) const;

  // Configures `EGL_ANDROID_blob_cache` on `display` if supported by ANGLE.
  void ConfigureBlobCache(EGLDisplay display, const std::string& cache_dir) const;

  PfnEglGetDisplay eglGetDisplay = nullptr;
  PfnEglGetPlatformDisplayExt eglGetPlatformDisplayEXT = nullptr;
  PFNEGLCREATEDEVICEANGLEPROC eglCreateDeviceANGLE = nullptr;
  PFNEGLRELEASEDEVICEANGLEPROC eglReleaseDeviceANGLE = nullptr;
  PfnEglInitialize eglInitialize = nullptr;
  PfnEglTerminate eglTerminate = nullptr;
  PfnEglChooseConfig eglChooseConfig = nullptr;
  PfnEglCreateContext eglCreateContext = nullptr;
  PfnEglDestroyContext eglDestroyContext = nullptr;
  PfnEglCreatePbufferFromClientBuffer eglCreatePbufferFromClientBuffer = nullptr;
  PfnEglDestroySurface eglDestroySurface = nullptr;
  PfnEglMakeCurrent eglMakeCurrent = nullptr;
  PfnEglGetError eglGetError = nullptr;
  PfnEglGetProcAddress eglGetProcAddress = nullptr;
  PfnEglQueryString eglQueryString = nullptr;
  PfnEglReleaseThread eglReleaseThread = nullptr;
  PfnEglSetBlobCacheFuncsAndroid eglSetBlobCacheFuncsANDROID = nullptr;
  PfnGlFlush glFlush = nullptr;
  PfnGlFinish glFinish = nullptr;
  PfnGlGetString glGetString = nullptr;
  PfnGlFenceSync glFenceSync = nullptr;
  PfnGlClientWaitSync glClientWaitSync = nullptr;
  PfnGlDeleteSync glDeleteSync = nullptr;

 private:
  HMODULE egl_module_ = nullptr;
  HMODULE gles_module_ = nullptr;
};

}  // namespace rune_gl

#endif  // RUNE_GL_TEXTURE_WINDOWS_ANGLE_LOADER_H_
