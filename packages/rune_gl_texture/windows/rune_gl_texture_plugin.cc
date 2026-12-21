#include "include/rune_gl_texture/rune_gl_texture_plugin_c_api.h"

#include <flutter/method_channel.h>
#include <flutter/plugin_registrar_windows.h>
#include <flutter/standard_method_codec.h>

#include <cstdint>
#include <memory>
#include <string>
#include <unordered_map>
#include <utility>

#include "rune_gl_texture_windows.h"

namespace rune_gl {

namespace {

constexpr char kChannelName[] = "rune_gl_texture";

bool LookupInt(const flutter::EncodableMap& map,
               const char* key,
               int64_t* out) {
  const auto it = map.find(flutter::EncodableValue(key));
  if (it == map.end()) {
    return false;
  }
  if (std::holds_alternative<int32_t>(it->second)) {
    *out = static_cast<int64_t>(std::get<int32_t>(it->second));
    return true;
  }
  if (std::holds_alternative<int64_t>(it->second)) {
    *out = std::get<int64_t>(it->second);
    return true;
  }
  return false;
}

bool LookupString(const flutter::EncodableMap& map,
                  const char* key,
                  std::string* out) {
  const auto it = map.find(flutter::EncodableValue(key));
  if (it == map.end()) {
    return false;
  }
  if (const auto* str = std::get_if<std::string>(&it->second)) {
    *out = *str;
    return true;
  }
  return false;
}

uint32_t ClampDim(int64_t value) {
  if (value < 2) {
    return 2u;
  }
  if (value > 8192) {
    return 8192u;
  }
  return static_cast<uint32_t>(value);
}

class RuneGlTexturePlugin : public flutter::Plugin {
 public:
  static void RegisterWithRegistrar(
      flutter::PluginRegistrarWindows* registrar,
      FlutterDesktopTextureRegistrarRef c_texture_registrar) {
    auto channel =
        std::make_unique<flutter::MethodChannel<flutter::EncodableValue>>(
            registrar->messenger(), kChannelName,
            &flutter::StandardMethodCodec::GetInstance());

    auto plugin = std::make_unique<RuneGlTexturePlugin>(c_texture_registrar);
    channel->SetMethodCallHandler(
        [plugin_ptr = plugin.get()](
            const flutter::MethodCall<flutter::EncodableValue>& call,
            std::unique_ptr<flutter::MethodResult<flutter::EncodableValue>>
                result) {
          plugin_ptr->HandleMethodCall(call, std::move(result));
        });

    plugin->channel_ = std::move(channel);
    registrar->AddPlugin(std::move(plugin));
  }

  explicit RuneGlTexturePlugin(
      FlutterDesktopTextureRegistrarRef c_texture_registrar)
      : texture_registrar_(c_texture_registrar) {}

  ~RuneGlTexturePlugin() override {
    for (auto& entry : textures_) {
      if (entry.second != nullptr) {
        entry.second->Dispose();
      }
    }
    textures_.clear();
  }

 private:
  void HandleMethodCall(
      const flutter::MethodCall<flutter::EncodableValue>& call,
      std::unique_ptr<flutter::MethodResult<flutter::EncodableValue>> result) {
    const auto* args =
        std::get_if<flutter::EncodableMap>(call.arguments());
    const std::string& method = call.method_name();

    if (method == "create") {
      HandleCreate(args, std::move(result));
    } else if (method == "resize") {
      HandleResize(args, std::move(result));
    } else if (method == "setScene") {
      HandleSetScene(args, std::move(result));
    } else if (method == "markFrameAvailable") {
      HandleMarkFrameAvailable(args, std::move(result));
    } else if (method == "startWarmup") {
      HandleStartWarmup(args, std::move(result));
    } else if (method == "getWarmupProgress") {
      HandleGetWarmupProgress(args, std::move(result));
    } else if (method == "dispose") {
      HandleDispose(args, std::move(result));
    } else {
      result->NotImplemented();
    }
  }

  void HandleCreate(
      const flutter::EncodableMap* args,
      std::unique_ptr<flutter::MethodResult<flutter::EncodableValue>> result) {
    if (args == nullptr) {
      result->Error("INVALID_ARGS", "create requires an argument map");
      return;
    }

    int64_t width = 2;
    int64_t height = 2;
    LookupInt(*args, "width", &width);
    LookupInt(*args, "height", &height);

    CreateOptions opts;
    opts.width = ClampDim(width);
    opts.height = ClampDim(height);
    LookupString(*args, "shaderDir", &opts.shader_dir);
    LookupString(*args, "assetDir", &opts.asset_dir);
    LookupString(*args, "cacheDir", &opts.cache_dir);
    LookupString(*args, "sceneId", &opts.scene_id);

    CreateError err;
    auto texture =
        RuneGlTextureWindows::Create(texture_registrar_, opts, &err);
    if (texture == nullptr) {
      result->Error(err.code.empty() ? "CREATE_FAILED" : err.code,
                    err.message.empty() ? "Failed to create RuneGlTexture"
                                        : err.message);
      return;
    }

    const int64_t texture_id = texture->texture_id();
    textures_[texture_id] = std::move(texture);
    result->Success(flutter::EncodableValue(texture_id));
  }

  void HandleResize(
      const flutter::EncodableMap* args,
      std::unique_ptr<flutter::MethodResult<flutter::EncodableValue>> result) {
    int64_t texture_id = -1;
    int64_t width = 2;
    int64_t height = 2;
    if (args == nullptr || !LookupInt(*args, "textureId", &texture_id) ||
        !LookupInt(*args, "width", &width) ||
        !LookupInt(*args, "height", &height)) {
      result->Error("INVALID_ARGS",
                    "resize requires textureId, width, height");
      return;
    }

    const auto it = textures_.find(texture_id);
    if (it == textures_.end() || it->second == nullptr) {
      result->Error("NOT_FOUND", "Unknown textureId");
      return;
    }

    it->second->Resize(ClampDim(width), ClampDim(height));
    result->Success();
  }

  void HandleSetScene(
      const flutter::EncodableMap* args,
      std::unique_ptr<flutter::MethodResult<flutter::EncodableValue>> result) {
    int64_t texture_id = -1;
    std::string scene_id;
    if (args == nullptr || !LookupInt(*args, "textureId", &texture_id) ||
        !LookupString(*args, "sceneId", &scene_id)) {
      result->Error("INVALID_ARGS", "setScene requires textureId and sceneId");
      return;
    }

    const auto it = textures_.find(texture_id);
    if (it == textures_.end() || it->second == nullptr) {
      result->Error("NOT_FOUND", "Unknown textureId");
      return;
    }

    std::string err;
    if (!it->second->SetScene(scene_id, &err)) {
      result->Error("SET_SCENE_FAILED",
                    err.empty() ? "Failed to set scene" : err);
      return;
    }
    result->Success();
  }

  void HandleMarkFrameAvailable(
      const flutter::EncodableMap* args,
      std::unique_ptr<flutter::MethodResult<flutter::EncodableValue>> result) {
    int64_t texture_id = -1;
    if (args == nullptr || !LookupInt(*args, "textureId", &texture_id)) {
      result->Error("INVALID_ARGS", "markFrameAvailable requires textureId");
      return;
    }

    const auto it = textures_.find(texture_id);
    if (it != textures_.end() && it->second != nullptr) {
      it->second->RequestFrame();
    }
    result->Success();
  }

  static flutter::EncodableValue EncodeWarmupProgress(const WarmupProgress& p,
                                                      bool active) {
    flutter::EncodableMap map;
    map[flutter::EncodableValue("active")] = flutter::EncodableValue(active);
    map[flutter::EncodableValue("completedSteps")] =
        flutter::EncodableValue(static_cast<int32_t>(p.completed_steps));
    map[flutter::EncodableValue("totalSteps")] =
        flutter::EncodableValue(static_cast<int32_t>(p.total_steps));
    map[flutter::EncodableValue("progress")] =
        flutter::EncodableValue(static_cast<double>(p.progress));
    map[flutter::EncodableValue("etaSeconds")] =
        flutter::EncodableValue(static_cast<double>(p.eta_seconds));
    map[flutter::EncodableValue("currentSceneId")] =
        flutter::EncodableValue(p.current_scene_id);
    map[flutter::EncodableValue("isComplete")] =
        flutter::EncodableValue(p.is_complete != 0);
    return flutter::EncodableValue(std::move(map));
  }

  void HandleStartWarmup(
      const flutter::EncodableMap* args,
      std::unique_ptr<flutter::MethodResult<flutter::EncodableValue>> result) {
    int64_t texture_id = -1;
    int64_t tier = 2;
    if (args == nullptr || !LookupInt(*args, "textureId", &texture_id)) {
      result->Error("INVALID_ARGS", "startWarmup requires textureId");
      return;
    }
    LookupInt(*args, "tier", &tier);
    if (tier < 0 || tier > 3) {
      result->Error("INVALID_ARGS", "startWarmup tier must be in 0..=3");
      return;
    }

    const auto it = textures_.find(texture_id);
    if (it == textures_.end() || it->second == nullptr) {
      result->Error("NOT_FOUND", "Unknown textureId");
      return;
    }

    WarmupProgress progress{};
    bool active = false;
    std::string err;
    if (!it->second->StartWarmup(static_cast<uint32_t>(tier), &progress,
                                 &active, &err)) {
      result->Error("WARMUP_FAILED",
                    err.empty() ? "Failed to start warmup" : err);
      return;
    }
    result->Success(EncodeWarmupProgress(progress, active));
  }

  void HandleGetWarmupProgress(
      const flutter::EncodableMap* args,
      std::unique_ptr<flutter::MethodResult<flutter::EncodableValue>> result) {
    int64_t texture_id = -1;
    if (args == nullptr || !LookupInt(*args, "textureId", &texture_id)) {
      result->Error("INVALID_ARGS", "getWarmupProgress requires textureId");
      return;
    }

    const auto it = textures_.find(texture_id);
    if (it == textures_.end() || it->second == nullptr) {
      result->Success();
      return;
    }

    WarmupProgress progress{};
    bool active = false;
    if (!it->second->GetWarmupProgress(&progress, &active)) {
      result->Success();
      return;
    }
    result->Success(EncodeWarmupProgress(progress, active));
  }

  void HandleDispose(
      const flutter::EncodableMap* args,
      std::unique_ptr<flutter::MethodResult<flutter::EncodableValue>> result) {
    int64_t texture_id = -1;
    if (args == nullptr || !LookupInt(*args, "textureId", &texture_id)) {
      result->Error("INVALID_ARGS", "dispose requires textureId");
      return;
    }

    const auto it = textures_.find(texture_id);
    if (it != textures_.end()) {
      auto texture = std::move(it->second);
      textures_.erase(it);
      if (texture != nullptr) {
        texture->Dispose();
      }
    }
    result->Success();
  }

  FlutterDesktopTextureRegistrarRef texture_registrar_ = nullptr;
  std::unique_ptr<flutter::MethodChannel<flutter::EncodableValue>> channel_;
  std::unordered_map<int64_t, std::shared_ptr<RuneGlTextureWindows>> textures_;
};

}  // namespace

}  // namespace rune_gl

void RuneGlTexturePluginCApiRegisterWithRegistrar(
    FlutterDesktopPluginRegistrarRef registrar) {
  auto* cpp_registrar =
      flutter::PluginRegistrarManager::GetInstance()
          ->GetRegistrar<flutter::PluginRegistrarWindows>(registrar);
  FlutterDesktopTextureRegistrarRef c_texture_registrar =
      FlutterDesktopRegistrarGetTextureRegistrar(registrar);
  rune_gl::RuneGlTexturePlugin::RegisterWithRegistrar(cpp_registrar,
                                                      c_texture_registrar);
}
