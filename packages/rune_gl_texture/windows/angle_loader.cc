#include "angle_loader.h"

#include <atomic>
#include <cstring>
#include <mutex>
#include <vector>

namespace rune_gl {

namespace {

constexpr uint32_t kBlobFileMagic = 0x424C4252u;  // 'RBLB'
constexpr size_t kMaxBlobKeyBytes = 64u * 1024u;
constexpr size_t kMaxBlobValueBytes = 16u * 1024u * 1024u;

struct BlobCacheState {
  std::mutex mutex;
  std::wstring root_dir;
  std::atomic<uint64_t> tmp_counter{0};
};

BlobCacheState& GlobalBlobCache() {
  static BlobCacheState* state = new BlobCacheState();
  return *state;
}

std::wstring Utf8ToWide(const std::string& utf8) {
  if (utf8.empty()) {
    return std::wstring();
  }
  const int needed = MultiByteToWideChar(
      CP_UTF8, 0, utf8.data(), static_cast<int>(utf8.size()), nullptr, 0);
  if (needed <= 0) {
    return std::wstring();
  }
  std::wstring out(static_cast<size_t>(needed), L'\0');
  MultiByteToWideChar(CP_UTF8, 0, utf8.data(), static_cast<int>(utf8.size()),
                      out.data(), needed);
  return out;
}

bool EnsureDirectoryRecursive(const std::wstring& dir) {
  if (dir.empty()) {
    return false;
  }
  DWORD attrs = GetFileAttributesW(dir.c_str());
  if (attrs != INVALID_FILE_ATTRIBUTES &&
      (attrs & FILE_ATTRIBUTE_DIRECTORY) != 0) {
    return true;
  }

  std::wstring normalized = dir;
  for (wchar_t& ch : normalized) {
    if (ch == L'/') {
      ch = L'\\';
    }
  }
  while (normalized.size() > 3 && normalized.back() == L'\\') {
    normalized.pop_back();
  }

  size_t pos = 0;
  if (normalized.size() >= 2 && normalized[1] == L':') {
    pos = 3;
  } else if (normalized.size() >= 2 && normalized[0] == L'\\' &&
             normalized[1] == L'\\') {
    pos = normalized.find(L'\\', 2);
    if (pos != std::wstring::npos) {
      pos = normalized.find(L'\\', pos + 1);
    }
  }

  while (pos != std::wstring::npos && pos < normalized.size()) {
    size_t next = normalized.find(L'\\', pos);
    std::wstring sub = (next == std::wstring::npos)
                           ? normalized
                           : normalized.substr(0, next);
    if (!sub.empty()) {
      DWORD sub_attrs = GetFileAttributesW(sub.c_str());
      if (sub_attrs == INVALID_FILE_ATTRIBUTES) {
        if (!CreateDirectoryW(sub.c_str(), nullptr)) {
          DWORD err = GetLastError();
          if (err != ERROR_ALREADY_EXISTS) {
            return false;
          }
        }
      } else if ((sub_attrs & FILE_ATTRIBUTE_DIRECTORY) == 0) {
        return false;
      }
    }
    if (next == std::wstring::npos) {
      break;
    }
    pos = next + 1;
  }

  attrs = GetFileAttributesW(normalized.c_str());
  return attrs != INVALID_FILE_ATTRIBUTES &&
         (attrs & FILE_ATTRIBUTE_DIRECTORY) != 0;
}

// Compute a 128-bit digest (two independent 64-bit FNV-1a lanes) as 32 hex
// characters. Exact key bytes are stored in the file header and verified on
// read to prevent any hash-collision corruption.
std::wstring HashBlobKeyHex(const uint8_t* data, size_t size) {
  uint64_t h1 = 14695981039346656037ULL;
  uint64_t h2 = 0x9E3779B97F4A7C15ULL;
  for (size_t i = 0; i < size; ++i) {
    h1 ^= static_cast<uint64_t>(data[i]);
    h1 *= 1099511628211ULL;
    h2 ^= static_cast<uint64_t>(data[i]) + (static_cast<uint64_t>(i) & 0xFFu);
    h2 *= 0xBF58476D1CE4E5B9ULL;
    h2 ^= (h2 >> 31);
  }
  static constexpr wchar_t kHex[] = L"0123456789abcdef";
  std::wstring out(32, L'0');
  for (int i = 0; i < 16; ++i) {
    out[static_cast<size_t>(15 - i)] = kHex[h1 & 0xFu];
    h1 >>= 4;
    out[static_cast<size_t>(31 - i)] = kHex[h2 & 0xFu];
    h2 >>= 4;
  }
  return out;
}

bool WriteAllBytes(HANDLE file, const void* data, size_t size) {
  const auto* ptr = static_cast<const uint8_t*>(data);
  size_t remaining = size;
  while (remaining > 0) {
    const DWORD chunk = remaining > 0x40000000u
                            ? 0x40000000u
                            : static_cast<DWORD>(remaining);
    DWORD written = 0;
    if (!WriteFile(file, ptr, chunk, &written, nullptr) || written != chunk) {
      return false;
    }
    ptr += written;
    remaining -= written;
  }
  return true;
}

bool ReadAllBytes(HANDLE file, void* data, size_t size) {
  auto* ptr = static_cast<uint8_t*>(data);
  size_t remaining = size;
  while (remaining > 0) {
    const DWORD chunk = remaining > 0x40000000u
                            ? 0x40000000u
                            : static_cast<DWORD>(remaining);
    DWORD read_bytes = 0;
    if (!ReadFile(file, ptr, chunk, &read_bytes, nullptr) ||
        read_bytes == 0) {
      return false;
    }
    ptr += read_bytes;
    remaining -= read_bytes;
  }
  return true;
}

struct BlobFileHeader {
  uint32_t magic;
  uint32_t key_size;
  uint32_t value_size;
};

void __stdcall SetBlobCacheCallback(const void* key,
                                    EGLsizeiANDROID keySize,
                                    const void* value,
                                    EGLsizeiANDROID valueSize) {
  if (key == nullptr || value == nullptr || keySize <= 0 || valueSize <= 0) {
    return;
  }
  const size_t key_len = static_cast<size_t>(keySize);
  const size_t val_len = static_cast<size_t>(valueSize);
  if (key_len > kMaxBlobKeyBytes || val_len > kMaxBlobValueBytes) {
    return;
  }

  auto& cache = GlobalBlobCache();
  std::wstring root;
  {
    std::lock_guard<std::mutex> lock(cache.mutex);
    root = cache.root_dir;
  }
  if (root.empty()) {
    return;
  }

  const std::wstring key_hex =
      HashBlobKeyHex(static_cast<const uint8_t*>(key), key_len);
  const std::wstring final_path = root + L"\\" + key_hex + L".blob";
  const uint64_t seq = cache.tmp_counter.fetch_add(1, std::memory_order_relaxed);
  const std::wstring tmp_path = root + L"\\" + key_hex + L"." +
                                std::to_wstring(GetCurrentProcessId()) + L"." +
                                std::to_wstring(seq) + L".tmp";

  HANDLE file = CreateFileW(tmp_path.c_str(), GENERIC_WRITE, 0, nullptr,
                            CREATE_ALWAYS, FILE_ATTRIBUTE_NORMAL, nullptr);
  if (file == INVALID_HANDLE_VALUE) {
    return;
  }

  const BlobFileHeader header{
      kBlobFileMagic,
      static_cast<uint32_t>(key_len),
      static_cast<uint32_t>(val_len),
  };
  bool ok = WriteAllBytes(file, &header, sizeof(header)) &&
            WriteAllBytes(file, key, key_len) &&
            WriteAllBytes(file, value, val_len);
  CloseHandle(file);

  if (!ok) {
    DeleteFileW(tmp_path.c_str());
    return;
  }

  std::lock_guard<std::mutex> lock(cache.mutex);
  if (!MoveFileExW(tmp_path.c_str(), final_path.c_str(),
                   MOVEFILE_REPLACE_EXISTING)) {
    DeleteFileW(tmp_path.c_str());
  }
}

EGLsizeiANDROID __stdcall GetBlobCacheCallback(const void* key,
                                               EGLsizeiANDROID keySize,
                                               void* value,
                                               EGLsizeiANDROID valueSize) {
  if (key == nullptr || keySize <= 0 || valueSize < 0) {
    return 0;
  }
  const size_t key_len = static_cast<size_t>(keySize);
  if (key_len > kMaxBlobKeyBytes) {
    return 0;
  }

  auto& cache = GlobalBlobCache();
  std::wstring root;
  {
    std::lock_guard<std::mutex> lock(cache.mutex);
    root = cache.root_dir;
  }
  if (root.empty()) {
    return 0;
  }

  const std::wstring key_hex =
      HashBlobKeyHex(static_cast<const uint8_t*>(key), key_len);
  const std::wstring path = root + L"\\" + key_hex + L".blob";

  HANDLE file = CreateFileW(path.c_str(), GENERIC_READ,
                            FILE_SHARE_READ | FILE_SHARE_DELETE, nullptr,
                            OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL, nullptr);
  if (file == INVALID_HANDLE_VALUE) {
    return 0;
  }

  LARGE_INTEGER file_size{};
  if (!GetFileSizeEx(file, &file_size) ||
      file_size.QuadPart < static_cast<LONGLONG>(sizeof(BlobFileHeader))) {
    CloseHandle(file);
    return 0;
  }

  BlobFileHeader header{};
  if (!ReadAllBytes(file, &header, sizeof(header)) ||
      header.magic != kBlobFileMagic || header.key_size != key_len ||
      header.value_size == 0 || header.value_size > kMaxBlobValueBytes) {
    CloseHandle(file);
    return 0;
  }

  const uint64_t expected_total = static_cast<uint64_t>(sizeof(BlobFileHeader)) +
                                  static_cast<uint64_t>(header.key_size) +
                                  static_cast<uint64_t>(header.value_size);
  if (static_cast<uint64_t>(file_size.QuadPart) != expected_total) {
    CloseHandle(file);
    return 0;
  }

  std::vector<uint8_t> stored_key(key_len);
  if (!ReadAllBytes(file, stored_key.data(), key_len) ||
      std::memcmp(stored_key.data(), key, key_len) != 0) {
    CloseHandle(file);
    return 0;
  }

  const EGLsizeiANDROID val_len = static_cast<EGLsizeiANDROID>(header.value_size);
  if (value != nullptr && valueSize >= val_len) {
    if (!ReadAllBytes(file, value, header.value_size)) {
      CloseHandle(file);
      return 0;
    }
  }

  CloseHandle(file);
  return val_len;
}

HMODULE LoadDllNearExecutableOrPath(const wchar_t* dll_name) {
  wchar_t exe_path[MAX_PATH] = {};
  DWORD len = GetModuleFileNameW(nullptr, exe_path, MAX_PATH);
  if (len > 0 && len < MAX_PATH) {
    std::wstring dir(exe_path, len);
    size_t sep = dir.find_last_of(L"\\/");
    if (sep != std::wstring::npos) {
      std::wstring candidate = dir.substr(0, sep + 1) + dll_name;
      HMODULE mod = LoadLibraryExW(
          candidate.c_str(), nullptr,
          LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_DEFAULT_DIRS);
      if (mod != nullptr) {
        return mod;
      }
    }
  }
  return LoadLibraryW(dll_name);
}

template <typename Fn>
bool LoadProc(HMODULE mod, const char* name, Fn* out) {
  FARPROC proc = GetProcAddress(mod, name);
  if (proc == nullptr) {
    return false;
  }
  *out = reinterpret_cast<Fn>(proc);
  return true;
}

}  // namespace

AngleLoader::~AngleLoader() { Unload(); }

bool AngleLoader::Load(std::string* error_out) {
  if (IsLoaded()) {
    return true;
  }

  HMODULE egl_mod = LoadDllNearExecutableOrPath(L"libEGL.dll");
  if (egl_mod == nullptr) {
    if (error_out != nullptr) {
      *error_out =
          "Could not load libEGL.dll (install or bundle ANGLE libEGL.dll and "
          "libGLESv2.dll next to the application executable)";
    }
    return false;
  }

  HMODULE gles_mod = LoadDllNearExecutableOrPath(L"libGLESv2.dll");
  if (gles_mod == nullptr) {
    FreeLibrary(egl_mod);
    if (error_out != nullptr) {
      *error_out =
          "Could not load libGLESv2.dll (install or bundle ANGLE libEGL.dll "
          "and libGLESv2.dll next to the application executable)";
    }
    return false;
  }

  const bool ok =
      LoadProc(egl_mod, "eglGetDisplay", &eglGetDisplay) &&
      LoadProc(egl_mod, "eglInitialize", &eglInitialize) &&
      LoadProc(egl_mod, "eglTerminate", &eglTerminate) &&
      LoadProc(egl_mod, "eglChooseConfig", &eglChooseConfig) &&
      LoadProc(egl_mod, "eglCreateContext", &eglCreateContext) &&
      LoadProc(egl_mod, "eglDestroyContext", &eglDestroyContext) &&
      LoadProc(egl_mod, "eglCreatePbufferFromClientBuffer",
               &eglCreatePbufferFromClientBuffer) &&
      LoadProc(egl_mod, "eglDestroySurface", &eglDestroySurface) &&
      LoadProc(egl_mod, "eglMakeCurrent", &eglMakeCurrent) &&
      LoadProc(egl_mod, "eglGetError", &eglGetError) &&
      LoadProc(egl_mod, "eglGetProcAddress", &eglGetProcAddress) &&
      LoadProc(egl_mod, "eglQueryString", &eglQueryString) &&
      LoadProc(egl_mod, "eglReleaseThread", &eglReleaseThread) &&
      LoadProc(gles_mod, "glFlush", &glFlush) &&
      LoadProc(gles_mod, "glFinish", &glFinish) &&
      LoadProc(gles_mod, "glGetString", &glGetString);

  if (!ok) {
    FreeLibrary(gles_mod);
    FreeLibrary(egl_mod);
    Unload();
    if (error_out != nullptr) {
      *error_out =
          "Loaded libEGL.dll/libGLESv2.dll but required EGL/GLES3 entry points "
          "were missing";
    }
    return false;
  }

  eglGetPlatformDisplayEXT = reinterpret_cast<PfnEglGetPlatformDisplayExt>(
      eglGetProcAddress("eglGetPlatformDisplayEXT"));
  eglCreateDeviceANGLE = reinterpret_cast<PFNEGLCREATEDEVICEANGLEPROC>(
      eglGetProcAddress("eglCreateDeviceANGLE"));
  eglReleaseDeviceANGLE = reinterpret_cast<PFNEGLRELEASEDEVICEANGLEPROC>(
      eglGetProcAddress("eglReleaseDeviceANGLE"));
  eglSetBlobCacheFuncsANDROID =
      reinterpret_cast<PfnEglSetBlobCacheFuncsAndroid>(
          eglGetProcAddress("eglSetBlobCacheFuncsANDROID"));

  if (!LoadProc(gles_mod, "glFenceSync", &glFenceSync)) {
    glFenceSync =
        reinterpret_cast<PfnGlFenceSync>(eglGetProcAddress("glFenceSync"));
  }
  if (!LoadProc(gles_mod, "glClientWaitSync", &glClientWaitSync)) {
    glClientWaitSync = reinterpret_cast<PfnGlClientWaitSync>(
        eglGetProcAddress("glClientWaitSync"));
  }
  if (!LoadProc(gles_mod, "glDeleteSync", &glDeleteSync)) {
    glDeleteSync =
        reinterpret_cast<PfnGlDeleteSync>(eglGetProcAddress("glDeleteSync"));
  }

  egl_module_ = egl_mod;
  gles_module_ = gles_mod;
  return true;
}

void AngleLoader::Unload() {
  eglGetDisplay = nullptr;
  eglGetPlatformDisplayEXT = nullptr;
  eglCreateDeviceANGLE = nullptr;
  eglReleaseDeviceANGLE = nullptr;
  eglInitialize = nullptr;
  eglTerminate = nullptr;
  eglChooseConfig = nullptr;
  eglCreateContext = nullptr;
  eglDestroyContext = nullptr;
  eglCreatePbufferFromClientBuffer = nullptr;
  eglDestroySurface = nullptr;
  eglMakeCurrent = nullptr;
  eglGetError = nullptr;
  eglGetProcAddress = nullptr;
  eglQueryString = nullptr;
  eglReleaseThread = nullptr;
  eglSetBlobCacheFuncsANDROID = nullptr;
  glFlush = nullptr;
  glFinish = nullptr;
  glGetString = nullptr;
  glFenceSync = nullptr;
  glClientWaitSync = nullptr;
  glDeleteSync = nullptr;

  if (gles_module_ != nullptr) {
    FreeLibrary(gles_module_);
    gles_module_ = nullptr;
  }
  if (egl_module_ != nullptr) {
    FreeLibrary(egl_module_);
    egl_module_ = nullptr;
  }
}

const void* AngleLoader::ResolveGlProc(const char* name) const {
  if (name == nullptr) {
    return nullptr;
  }
  if (eglGetProcAddress != nullptr) {
    void* proc = eglGetProcAddress(name);
    if (proc != nullptr) {
      return proc;
    }
  }
  if (gles_module_ != nullptr) {
    FARPROC proc = GetProcAddress(gles_module_, name);
    if (proc != nullptr) {
      return reinterpret_cast<const void*>(proc);
    }
  }
  return nullptr;
}

void AngleLoader::ConfigureBlobCache(EGLDisplay display,
                                     const std::string& cache_dir) const {
  if (display == kEglNoDisplay || cache_dir.empty() ||
      eglSetBlobCacheFuncsANDROID == nullptr || eglQueryString == nullptr) {
    return;
  }

  const char* exts = eglQueryString(display, kEglExtensions);
  if (exts == nullptr ||
      std::strstr(exts, "EGL_ANDROID_blob_cache") == nullptr) {
    return;
  }

  std::wstring root = Utf8ToWide(cache_dir);
  if (root.empty()) {
    return;
  }
  if (root.back() != L'\\' && root.back() != L'/') {
    root.push_back(L'\\');
  }
  root += L"angle_blob_cache";

  if (!EnsureDirectoryRecursive(root)) {
    return;
  }

  {
    auto& cache = GlobalBlobCache();
    std::lock_guard<std::mutex> lock(cache.mutex);
    cache.root_dir = root;
  }

  eglSetBlobCacheFuncsANDROID(display, &SetBlobCacheCallback,
                              &GetBlobCacheCallback);
}

}  // namespace rune_gl
