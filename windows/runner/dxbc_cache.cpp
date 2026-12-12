#include "dxbc_cache.h"

#include <windows.h>
#include <bcrypt.h>
#include <d3dcommon.h>
#include <shlobj.h>

#include <algorithm>
#include <atomic>
#include <cstdint>
#include <cstring>
#include <iterator>
#include <limits>
#include <mutex>
#include <string>
#include <vector>

namespace {

constexpr uint32_t kCacheMagic = 0x43425844u;  // 'DXBC'
constexpr uint32_t kCacheVersion = 1u;
constexpr uint64_t kMaxCachedPayloadBytes = 128ull * 1024ull * 1024ull;
constexpr char kHashDomainTag[] = "RUNE_DXBC_V1";

struct DxbcCacheHeader {
  uint32_t magic;
  uint32_t version;
  uint64_t payload_size;
};

static_assert(sizeof(DxbcCacheHeader) == 16,
              "DxbcCacheHeader must be exactly 16 bytes");

using D3DCompileFn = HRESULT(WINAPI*)(LPCVOID pSrcData,
                                      SIZE_T SrcDataSize,
                                      LPCSTR pSourceName,
                                      const D3D_SHADER_MACRO* pDefines,
                                      ID3DInclude* pInclude,
                                      LPCSTR pEntrypoint,
                                      LPCSTR pTarget,
                                      UINT Flags1,
                                      UINT Flags2,
                                      ID3DBlob** ppCode,
                                      ID3DBlob** ppErrorMsgs);

using D3DCreateBlobFn = HRESULT(WINAPI*)(SIZE_T Size, ID3DBlob** ppBlob);

std::atomic<bool> g_installed{false};
std::atomic<D3DCompileFn> g_real_d3d_compile{nullptr};
std::atomic<D3DCreateBlobFn> g_real_d3d_create_blob{nullptr};
std::atomic<uint64_t> g_compiler_file_size{0};
std::atomic<uint64_t> g_compiler_last_write_time{0};

bool CreateDirectoriesRecursively(const std::wstring& path) {
  if (path.empty()) {
    return false;
  }

  DWORD attrs = ::GetFileAttributesW(path.c_str());
  if (attrs != INVALID_FILE_ATTRIBUTES &&
      (attrs & FILE_ATTRIBUTE_DIRECTORY) != 0) {
    return true;
  }

  std::wstring current;
  current.reserve(path.size());

  size_t index = 0;
  // Preserve UNC prefix (\\server\share) or drive prefix (C:\).
  if (path.size() >= 2 && path[1] == L':') {
    current = path.substr(0, 2);
    index = 2;
  } else if (path.size() >= 2 && (path[0] == L'\\' || path[0] == L'/') &&
             (path[1] == L'\\' || path[1] == L'/')) {
    current = L"\\\\";
    index = 2;
    size_t server_end = path.find_first_of(L"\\/", index);
    if (server_end == std::wstring::npos) {
      return false;
    }
    size_t share_end = path.find_first_of(L"\\/", server_end + 1);
    if (share_end == std::wstring::npos) {
      current = path;
      index = path.size();
    } else {
      current = path.substr(0, share_end);
      index = share_end;
    }
  }

  while (index < path.size()) {
    while (index < path.size() &&
           (path[index] == L'\\' || path[index] == L'/')) {
      index++;
    }
    if (index >= path.size()) {
      break;
    }
    size_t next = path.find_first_of(L"\\/", index);
    std::wstring segment = (next == std::wstring::npos)
                               ? path.substr(index)
                               : path.substr(index, next - index);
    if (!current.empty() && current.back() != L'\\' && current.back() != L'/') {
      current.push_back(L'\\');
    }
    current.append(segment);

    if (!::CreateDirectoryW(current.c_str(), nullptr)) {
      DWORD err = ::GetLastError();
      if (err != ERROR_ALREADY_EXISTS) {
        return false;
      }
      DWORD check = ::GetFileAttributesW(current.c_str());
      if (check == INVALID_FILE_ATTRIBUTES ||
          (check & FILE_ATTRIBUTE_DIRECTORY) == 0) {
        return false;
      }
    }

    if (next == std::wstring::npos) {
      break;
    }
    index = next + 1;
  }

  attrs = ::GetFileAttributesW(path.c_str());
  return attrs != INVALID_FILE_ATTRIBUTES &&
         (attrs & FILE_ATTRIBUTE_DIRECTORY) != 0;
}

const std::wstring& GetCacheDirectory() {
  static std::once_flag init_flag;
  static std::wstring cache_dir;

  std::call_once(init_flag, []() {
    std::wstring candidate;

    DWORD env_len =
        ::GetEnvironmentVariableW(L"RUNE_DXBC_CACHE_DIR", nullptr, 0);
    if (env_len > 1) {
      std::wstring env_val(env_len, L'\0');
      DWORD written = ::GetEnvironmentVariableW(L"RUNE_DXBC_CACHE_DIR",
                                                env_val.data(), env_len);
      if (written > 0 && written < env_len) {
        env_val.resize(written);
        candidate = std::move(env_val);
      }
    }

    if (candidate.empty()) {
      PWSTR local_app_data = nullptr;
      if (SUCCEEDED(::SHGetKnownFolderPath(FOLDERID_LocalAppData, 0, nullptr,
                                           &local_app_data)) &&
          local_app_data != nullptr) {
        candidate = local_app_data;
        ::CoTaskMemFree(local_app_data);
        if (!candidate.empty() && candidate.back() != L'\\' &&
            candidate.back() != L'/') {
          candidate.push_back(L'\\');
        }
        candidate.append(L"Rune\\dxbc_cache");
      }
    }

    if (!candidate.empty() && CreateDirectoriesRecursively(candidate)) {
      while (!candidate.empty() &&
             (candidate.back() == L'\\' || candidate.back() == L'/')) {
        candidate.pop_back();
      }
      cache_dir = std::move(candidate);
    }
  });

  return cache_dir;
}

struct Sha256Context {
  BCRYPT_ALG_HANDLE alg = nullptr;
  DWORD object_length = 0;
  DWORD hash_length = 0;
  bool valid = false;
};

const Sha256Context& GetSha256Context() {
  static std::once_flag init_flag;
  static Sha256Context ctx;

  std::call_once(init_flag, []() {
    if (!BCRYPT_SUCCESS(::BCryptOpenAlgorithmProvider(
            &ctx.alg, BCRYPT_SHA256_ALGORITHM, nullptr, 0))) {
      return;
    }
    DWORD cb_data = 0;
    if (!BCRYPT_SUCCESS(::BCryptGetProperty(
            ctx.alg, BCRYPT_OBJECT_LENGTH,
            reinterpret_cast<PUCHAR>(&ctx.object_length),
            sizeof(ctx.object_length), &cb_data, 0))) {
      return;
    }
    if (!BCRYPT_SUCCESS(::BCryptGetProperty(
            ctx.alg, BCRYPT_HASH_LENGTH,
            reinterpret_cast<PUCHAR>(&ctx.hash_length),
            sizeof(ctx.hash_length), &cb_data, 0))) {
      return;
    }
    ctx.valid = (ctx.hash_length == 32 && ctx.object_length > 0);
  });

  return ctx;
}

class Sha256Hasher {
 public:
  bool Init() {
    const Sha256Context& ctx = GetSha256Context();
    if (!ctx.valid) {
      return false;
    }
    hash_object_.resize(ctx.object_length);
    return BCRYPT_SUCCESS(::BCryptCreateHash(
        ctx.alg, &hash_, hash_object_.data(),
        static_cast<ULONG>(hash_object_.size()), nullptr, 0, 0));
  }

  ~Sha256Hasher() {
    if (hash_ != nullptr) {
      ::BCryptDestroyHash(hash_);
    }
  }

  bool Update(const void* data, size_t size) {
    if (size == 0) {
      return true;
    }
    const auto* ptr = static_cast<const uint8_t*>(data);
    size_t remaining = size;
    while (remaining > 0) {
      const ULONG chunk = static_cast<ULONG>(std::min<size_t>(
          remaining, static_cast<size_t>(std::numeric_limits<ULONG>::max())));
      if (!BCRYPT_SUCCESS(::BCryptHashData(
              hash_, const_cast<PUCHAR>(ptr), chunk, 0))) {
        return false;
      }
      ptr += chunk;
      remaining -= chunk;
    }
    return true;
  }

  template <typename T>
  bool UpdatePod(const T& value) {
    return Update(&value, sizeof(T));
  }

  bool UpdateNullableString(const char* str) {
    if (str == nullptr) {
      const uint8_t present = 0;
      return UpdatePod(present);
    }
    const uint8_t present = 1;
    const size_t str_len = std::strlen(str);
    const uint64_t len64 = static_cast<uint64_t>(str_len);
    return UpdatePod(present) && UpdatePod(len64) && Update(str, str_len);
  }

  bool FinalizeHex(std::wstring* out_hex) {
    uint8_t digest[32] = {};
    if (!BCRYPT_SUCCESS(
            ::BCryptFinishHash(hash_, digest, sizeof(digest), 0))) {
      return false;
    }
    static constexpr wchar_t kHex[] = L"0123456789abcdef";
    out_hex->resize(64);
    for (size_t i = 0; i < sizeof(digest); ++i) {
      (*out_hex)[i * 2] = kHex[(digest[i] >> 4) & 0x0F];
      (*out_hex)[i * 2 + 1] = kHex[digest[i] & 0x0F];
    }
    return true;
  }

 private:
  BCRYPT_HASH_HANDLE hash_ = nullptr;
  std::vector<UCHAR> hash_object_;
};

bool ComputeCacheKey(LPCVOID src_data,
                     SIZE_T src_data_size,
                     const D3D_SHADER_MACRO* defines,
                     LPCSTR entrypoint,
                     LPCSTR target,
                     UINT flags1,
                     UINT flags2,
                     std::wstring* out_hex) {
  Sha256Hasher hasher;
  if (!hasher.Init()) {
    return false;
  }

  const uint64_t compiler_size =
      g_compiler_file_size.load(std::memory_order_relaxed);
  const uint64_t compiler_mtime =
      g_compiler_last_write_time.load(std::memory_order_relaxed);
  const uint64_t src_len = static_cast<uint64_t>(src_data_size);
  const uint32_t f1 = static_cast<uint32_t>(flags1);
  const uint32_t f2 = static_cast<uint32_t>(flags2);

  if (!hasher.Update(kHashDomainTag, sizeof(kHashDomainTag) - 1) ||
      !hasher.UpdatePod(compiler_size) ||
      !hasher.UpdatePod(compiler_mtime) ||
      !hasher.UpdatePod(src_len) ||
      !hasher.Update(src_data, src_data_size) ||
      !hasher.UpdateNullableString(entrypoint) ||
      !hasher.UpdateNullableString(target) ||
      !hasher.UpdatePod(f1) ||
      !hasher.UpdatePod(f2)) {
    return false;
  }

  uint64_t macro_count = 0;
  if (defines != nullptr) {
    for (const D3D_SHADER_MACRO* macro = defines; macro->Name != nullptr;
         ++macro) {
      if (!hasher.UpdateNullableString(macro->Name) ||
          !hasher.UpdateNullableString(macro->Definition)) {
        return false;
      }
      macro_count++;
    }
  }
  if (!hasher.UpdatePod(macro_count)) {
    return false;
  }

  return hasher.FinalizeHex(out_hex);
}

bool ReadExact(HANDLE file, void* buffer, uint64_t byte_count) {
  auto* dst = static_cast<uint8_t*>(buffer);
  uint64_t remaining = byte_count;
  while (remaining > 0) {
    const DWORD to_read =
        remaining > static_cast<uint64_t>(std::numeric_limits<DWORD>::max())
            ? std::numeric_limits<DWORD>::max()
            : static_cast<DWORD>(remaining);
    DWORD bytes_read = 0;
    if (!::ReadFile(file, dst, to_read, &bytes_read, nullptr) ||
        bytes_read == 0) {
      return false;
    }
    dst += bytes_read;
    remaining -= bytes_read;
  }
  return true;
}

bool WriteExact(HANDLE file, const void* buffer, uint64_t byte_count) {
  const auto* src = static_cast<const uint8_t*>(buffer);
  uint64_t remaining = byte_count;
  while (remaining > 0) {
    const DWORD to_write =
        remaining > static_cast<uint64_t>(std::numeric_limits<DWORD>::max())
            ? std::numeric_limits<DWORD>::max()
            : static_cast<DWORD>(remaining);
    DWORD bytes_written = 0;
    if (!::WriteFile(file, src, to_write, &bytes_written, nullptr) ||
        bytes_written != to_write) {
      return false;
    }
    src += bytes_written;
    remaining -= bytes_written;
  }
  return true;
}

bool TryReadCachedBlob(const std::wstring& cache_path,
                       D3DCreateBlobFn create_blob,
                       ID3DBlob** pp_code) {
  HANDLE file = ::CreateFileW(
      cache_path.c_str(), GENERIC_READ, FILE_SHARE_READ | FILE_SHARE_DELETE,
      nullptr, OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL, nullptr);
  if (file == INVALID_HANDLE_VALUE) {
    return false;
  }

  bool delete_corrupt = false;
  bool hit = false;

  LARGE_INTEGER file_size{};
  DxbcCacheHeader header{};
  if (!::GetFileSizeEx(file, &file_size) ||
      file_size.QuadPart < static_cast<LONGLONG>(sizeof(DxbcCacheHeader)) ||
      !ReadExact(file, &header, sizeof(header))) {
    delete_corrupt = true;
  } else if (header.magic != kCacheMagic || header.version != kCacheVersion ||
             header.payload_size == 0 ||
             header.payload_size > kMaxCachedPayloadBytes ||
             static_cast<uint64_t>(file_size.QuadPart) !=
                 sizeof(DxbcCacheHeader) + header.payload_size) {
    delete_corrupt = true;
  } else {
    ID3DBlob* blob = nullptr;
    HRESULT hr =
        create_blob(static_cast<SIZE_T>(header.payload_size), &blob);
    if (SUCCEEDED(hr) && blob != nullptr) {
      if (ReadExact(file, blob->GetBufferPointer(), header.payload_size)) {
        *pp_code = blob;
        hit = true;
      } else {
        blob->Release();
        delete_corrupt = true;
      }
    }
  }

  ::CloseHandle(file);

  if (delete_corrupt) {
    ::DeleteFileW(cache_path.c_str());
  }
  return hit;
}

void WriteCachedBlob(const std::wstring& cache_dir,
                     const std::wstring& key_hex,
                     const std::wstring& final_path,
                     const void* payload,
                     SIZE_T payload_size) {
  if (payload == nullptr || payload_size == 0 ||
      payload_size > kMaxCachedPayloadBytes) {
    return;
  }

  const DWORD pid = ::GetCurrentProcessId();
  const DWORD tid = ::GetCurrentThreadId();
  std::wstring tmp_path = cache_dir + L"\\" + key_hex + L"." +
                          std::to_wstring(pid) + L"." + std::to_wstring(tid) +
                          L".tmp";

  HANDLE file =
      ::CreateFileW(tmp_path.c_str(), GENERIC_WRITE, 0, nullptr, CREATE_ALWAYS,
                    FILE_ATTRIBUTE_NORMAL, nullptr);
  if (file == INVALID_HANDLE_VALUE) {
    return;
  }

  DxbcCacheHeader header{};
  header.magic = kCacheMagic;
  header.version = kCacheVersion;
  header.payload_size = static_cast<uint64_t>(payload_size);

  const bool written =
      WriteExact(file, &header, sizeof(header)) &&
      WriteExact(file, payload, static_cast<uint64_t>(payload_size));
  ::CloseHandle(file);

  if (!written || !::MoveFileExW(tmp_path.c_str(), final_path.c_str(),
                                 MOVEFILE_REPLACE_EXISTING)) {
    ::DeleteFileW(tmp_path.c_str());
  }
}

void CaptureModuleMetadata(HMODULE module) {
  wchar_t module_path[MAX_PATH * 4] = {};
  const DWORD len = ::GetModuleFileNameW(
      module, module_path, static_cast<DWORD>(std::size(module_path)));
  if (len == 0 || len >= std::size(module_path)) {
    return;
  }
  WIN32_FILE_ATTRIBUTE_DATA attr_data{};
  if (!::GetFileAttributesExW(module_path, GetFileExInfoStandard, &attr_data)) {
    return;
  }
  const uint64_t file_size =
      (static_cast<uint64_t>(attr_data.nFileSizeHigh) << 32) |
      static_cast<uint64_t>(attr_data.nFileSizeLow);
  const uint64_t last_write =
      (static_cast<uint64_t>(attr_data.ftLastWriteTime.dwHighDateTime) << 32) |
      static_cast<uint64_t>(attr_data.ftLastWriteTime.dwLowDateTime);
  g_compiler_file_size.store(file_size, std::memory_order_relaxed);
  g_compiler_last_write_time.store(last_write, std::memory_order_relaxed);
}

HRESULT WINAPI CachedD3DCompile(LPCVOID pSrcData,
                                SIZE_T SrcDataSize,
                                LPCSTR pSourceName,
                                const D3D_SHADER_MACRO* pDefines,
                                ID3DInclude* pInclude,
                                LPCSTR pEntrypoint,
                                LPCSTR pTarget,
                                UINT Flags1,
                                UINT Flags2,
                                ID3DBlob** ppCode,
                                ID3DBlob** ppErrorMsgs) {
  const D3DCompileFn real_compile =
      g_real_d3d_compile.load(std::memory_order_acquire);
  const D3DCreateBlobFn real_create_blob =
      g_real_d3d_create_blob.load(std::memory_order_acquire);
  if (real_compile == nullptr) {
    return E_FAIL;
  }

  const std::wstring& cache_dir = GetCacheDirectory();
  if (real_create_blob == nullptr || pInclude != nullptr || ppCode == nullptr ||
      pSrcData == nullptr || SrcDataSize == 0 || cache_dir.empty()) {
    return real_compile(pSrcData, SrcDataSize, pSourceName, pDefines, pInclude,
                        pEntrypoint, pTarget, Flags1, Flags2, ppCode,
                        ppErrorMsgs);
  }

  std::wstring key_hex;
  if (!ComputeCacheKey(pSrcData, SrcDataSize, pDefines, pEntrypoint, pTarget,
                       Flags1, Flags2, &key_hex)) {
    return real_compile(pSrcData, SrcDataSize, pSourceName, pDefines, pInclude,
                        pEntrypoint, pTarget, Flags1, Flags2, ppCode,
                        ppErrorMsgs);
  }

  const std::wstring cache_path = cache_dir + L"\\" + key_hex + L".dxbc";
  if (TryReadCachedBlob(cache_path, real_create_blob, ppCode)) {
    if (ppErrorMsgs != nullptr) {
      *ppErrorMsgs = nullptr;
    }
    return S_OK;
  }

  const HRESULT hr =
      real_compile(pSrcData, SrcDataSize, pSourceName, pDefines, pInclude,
                   pEntrypoint, pTarget, Flags1, Flags2, ppCode, ppErrorMsgs);
  if (SUCCEEDED(hr) && *ppCode != nullptr) {
    WriteCachedBlob(cache_dir, key_hex, cache_path,
                    (*ppCode)->GetBufferPointer(), (*ppCode)->GetBufferSize());
  }
  return hr;
}

FARPROC WINAPI HookedGetProcAddress(HMODULE hModule, LPCSTR lpProcName) {
  if (IS_INTRESOURCE(lpProcName) || std::strcmp(lpProcName, "D3DCompile") != 0) {
    return ::GetProcAddress(hModule, lpProcName);
  }

  const FARPROC real_compile = ::GetProcAddress(hModule, "D3DCompile");
  const FARPROC real_create_blob = ::GetProcAddress(hModule, "D3DCreateBlob");
  if (real_compile == nullptr || real_create_blob == nullptr) {
    return real_compile;
  }

  CaptureModuleMetadata(hModule);
  g_real_d3d_create_blob.store(
      reinterpret_cast<D3DCreateBlobFn>(real_create_blob),
      std::memory_order_release);
  g_real_d3d_compile.store(reinterpret_cast<D3DCompileFn>(real_compile),
                           std::memory_order_release);
  return reinterpret_cast<FARPROC>(&CachedD3DCompile);
}

void PatchModuleGetProcAddress(HMODULE module) {
  if (module == nullptr) {
    return;
  }

  auto* base = reinterpret_cast<uint8_t*>(module);
  auto* dos_header = reinterpret_cast<PIMAGE_DOS_HEADER>(base);
  if (dos_header->e_magic != IMAGE_DOS_SIGNATURE) {
    return;
  }

  auto* nt_headers =
      reinterpret_cast<PIMAGE_NT_HEADERS>(base + dos_header->e_lfanew);
  if (nt_headers->Signature != IMAGE_NT_SIGNATURE) {
    return;
  }

  const IMAGE_DATA_DIRECTORY& import_dir =
      nt_headers->OptionalHeader.DataDirectory[IMAGE_DIRECTORY_ENTRY_IMPORT];
  if (import_dir.VirtualAddress == 0 || import_dir.Size == 0) {
    return;
  }

  auto* descriptor = reinterpret_cast<PIMAGE_IMPORT_DESCRIPTOR>(
      base + import_dir.VirtualAddress);
  for (; descriptor->Name != 0; ++descriptor) {
    const char* dll_name = reinterpret_cast<const char*>(base + descriptor->Name);
    if (_stricmp(dll_name, "KERNEL32.dll") != 0) {
      continue;
    }
    if (descriptor->OriginalFirstThunk == 0 || descriptor->FirstThunk == 0) {
      continue;
    }

    auto* orig_thunk = reinterpret_cast<PIMAGE_THUNK_DATA>(
        base + descriptor->OriginalFirstThunk);
    auto* iat_thunk =
        reinterpret_cast<PIMAGE_THUNK_DATA>(base + descriptor->FirstThunk);

    for (; orig_thunk->u1.AddressOfData != 0; ++orig_thunk, ++iat_thunk) {
      if (IMAGE_SNAP_BY_ORDINAL(orig_thunk->u1.Ordinal)) {
        continue;
      }
      auto* import_by_name = reinterpret_cast<PIMAGE_IMPORT_BY_NAME>(
          base + orig_thunk->u1.AddressOfData);
      if (std::strcmp(reinterpret_cast<const char*>(import_by_name->Name),
                      "GetProcAddress") != 0) {
        continue;
      }

      DWORD old_protect = 0;
      if (::VirtualProtect(&iat_thunk->u1.Function,
                           sizeof(iat_thunk->u1.Function), PAGE_READWRITE,
                           &old_protect)) {
        iat_thunk->u1.Function =
            reinterpret_cast<ULONG_PTR>(&HookedGetProcAddress);
        DWORD restore_protect = 0;
        ::VirtualProtect(&iat_thunk->u1.Function,
                         sizeof(iat_thunk->u1.Function), old_protect,
                         &restore_protect);
        ::FlushInstructionCache(::GetCurrentProcess(), &iat_thunk->u1.Function,
                                sizeof(iat_thunk->u1.Function));
      }
      return;
    }
  }
}

}  // namespace

void InstallDxbcDiskCache() {
  if (g_installed.exchange(true, std::memory_order_acq_rel)) {
    return;
  }
  HMODULE flutter_module = ::GetModuleHandleW(L"flutter_windows.dll");
  PatchModuleGetProcAddress(flutter_module);
}
