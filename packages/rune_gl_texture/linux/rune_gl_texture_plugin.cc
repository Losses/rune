#include "include/rune_gl_texture/rune_gl_texture_plugin.h"

#include <flutter_linux/flutter_linux.h>
#include <glib-object.h>
#include <stdint.h>
#include <string.h>

#include "rune_gl_texture.h"

namespace {

constexpr char kChannelName[] = "rune_gl_texture";

const char* lookup_string(FlValue* map, const char* key) {
  if (map == nullptr || fl_value_get_type(map) != FL_VALUE_TYPE_MAP) {
    return nullptr;
  }
  FlValue* val = fl_value_lookup_string(map, key);
  if (val == nullptr || fl_value_get_type(val) != FL_VALUE_TYPE_STRING) {
    return nullptr;
  }
  return fl_value_get_string(val);
}

bool lookup_int(FlValue* map, const char* key, int64_t* out) {
  if (map == nullptr || fl_value_get_type(map) != FL_VALUE_TYPE_MAP) {
    return false;
  }
  FlValue* val = fl_value_lookup_string(map, key);
  if (val == nullptr || fl_value_get_type(val) != FL_VALUE_TYPE_INT) {
    return false;
  }
  *out = fl_value_get_int(val);
  return true;
}

uint32_t clamp_dim_i64(int64_t value) {
  if (value < 2) {
    return 2u;
  }
  if (value > 8192) {
    return 8192u;
  }
  return static_cast<uint32_t>(value);
}

}  // namespace

struct _RuneGlTexturePlugin {
  GObject parent_instance;

  FlPluginRegistrar* registrar;
  FlTextureRegistrar* texture_registrar;
  FlMethodChannel* channel;
  GHashTable* textures;
};

G_DEFINE_TYPE(RuneGlTexturePlugin, rune_gl_texture_plugin, g_object_get_type())

static FlMethodResponse* handle_create(RuneGlTexturePlugin* self,
                                       FlValue* args) {
  int64_t w = 2;
  int64_t h = 2;
  lookup_int(args, "width", &w);
  lookup_int(args, "height", &h);
  const char* shader_dir = lookup_string(args, "shaderDir");
  const char* asset_dir = lookup_string(args, "assetDir");
  const char* cache_dir = lookup_string(args, "cacheDir");
  const char* scene_id = lookup_string(args, "sceneId");

  g_autoptr(GError) error = nullptr;
  RuneGlTexture* texture = rune_gl_texture_new(
      clamp_dim_i64(w), clamp_dim_i64(h), shader_dir, asset_dir, cache_dir,
      scene_id, &error);
  if (texture == nullptr) {
    return FL_METHOD_RESPONSE(fl_method_error_response_new(
        "CREATE_FAILED",
        error != nullptr ? error->message : "Failed to create RuneGlTexture",
        nullptr));
  }

  if (!fl_texture_registrar_register_texture(self->texture_registrar,
                                             FL_TEXTURE(texture))) {
    g_object_unref(texture);
    return FL_METHOD_RESPONSE(fl_method_error_response_new(
        "REGISTER_FAILED", "Failed to register FlTextureGL", nullptr));
  }

  int64_t texture_id = fl_texture_get_id(FL_TEXTURE(texture));
  int64_t* key = g_new(int64_t, 1);
  *key = texture_id;
  g_hash_table_insert(self->textures, key, texture);

  g_autoptr(FlValue) result = fl_value_new_int(texture_id);
  return FL_METHOD_RESPONSE(fl_method_success_response_new(result));
}

static FlMethodResponse* handle_resize(RuneGlTexturePlugin* self,
                                       FlValue* args) {
  int64_t texture_id = -1;
  int64_t w = 2;
  int64_t h = 2;
  if (!lookup_int(args, "textureId", &texture_id) ||
      !lookup_int(args, "width", &w) || !lookup_int(args, "height", &h)) {
    return FL_METHOD_RESPONSE(fl_method_error_response_new(
        "INVALID_ARGS", "resize requires textureId, width, height", nullptr));
  }

  auto* texture = static_cast<RuneGlTexture*>(
      g_hash_table_lookup(self->textures, &texture_id));
  if (texture == nullptr) {
    return FL_METHOD_RESPONSE(fl_method_error_response_new(
        "NOT_FOUND", "Unknown textureId", nullptr));
  }

  rune_gl_texture_resize(texture, clamp_dim_i64(w), clamp_dim_i64(h));
  return FL_METHOD_RESPONSE(fl_method_success_response_new(nullptr));
}

static FlMethodResponse* handle_set_scene(RuneGlTexturePlugin* self,
                                          FlValue* args) {
  int64_t texture_id = -1;
  const char* scene_id = lookup_string(args, "sceneId");
  if (!lookup_int(args, "textureId", &texture_id) || scene_id == nullptr) {
    return FL_METHOD_RESPONSE(fl_method_error_response_new(
        "INVALID_ARGS", "setScene requires textureId and sceneId", nullptr));
  }

  auto* texture = static_cast<RuneGlTexture*>(
      g_hash_table_lookup(self->textures, &texture_id));
  if (texture == nullptr) {
    return FL_METHOD_RESPONSE(fl_method_error_response_new(
        "NOT_FOUND", "Unknown textureId", nullptr));
  }

  g_autoptr(GError) error = nullptr;
  if (!rune_gl_texture_set_scene(texture, scene_id, &error)) {
    return FL_METHOD_RESPONSE(fl_method_error_response_new(
        "SET_SCENE_FAILED",
        error != nullptr ? error->message : "Failed to set scene", nullptr));
  }

  return FL_METHOD_RESPONSE(fl_method_success_response_new(nullptr));
}

static FlValue* make_warmup_progress_value(const RuneGlWarmupProgress& p,
                                           gboolean active) {
  FlValue* map = fl_value_new_map();
  fl_value_set_string_take(map, "active", fl_value_new_bool(active != FALSE));
  fl_value_set_string_take(map, "completedSteps",
                           fl_value_new_int(p.completed_steps));
  fl_value_set_string_take(map, "totalSteps", fl_value_new_int(p.total_steps));
  fl_value_set_string_take(map, "progress", fl_value_new_float(p.progress));
  fl_value_set_string_take(map, "etaSeconds",
                           fl_value_new_float(p.eta_seconds));
  fl_value_set_string_take(map, "currentSceneId",
                           fl_value_new_int(p.current_scene_id));
  fl_value_set_string_take(map, "isComplete",
                           fl_value_new_bool(p.is_complete != 0));
  return map;
}

static FlMethodResponse* handle_start_warmup(RuneGlTexturePlugin* self,
                                             FlValue* args) {
  int64_t texture_id = -1;
  int64_t tier = 2;
  if (!lookup_int(args, "textureId", &texture_id)) {
    return FL_METHOD_RESPONSE(fl_method_error_response_new(
        "INVALID_ARGS", "startWarmup requires textureId", nullptr));
  }
  lookup_int(args, "tier", &tier);
  if (tier < 0 || tier > 3) {
    return FL_METHOD_RESPONSE(fl_method_error_response_new(
        "INVALID_ARGS", "startWarmup tier must be in 0..=3", nullptr));
  }

  auto* texture = static_cast<RuneGlTexture*>(
      g_hash_table_lookup(self->textures, &texture_id));
  if (texture == nullptr) {
    return FL_METHOD_RESPONSE(fl_method_error_response_new(
        "NOT_FOUND", "Unknown textureId", nullptr));
  }

  RuneGlWarmupProgress progress{};
  gboolean active = FALSE;
  g_autoptr(GError) error = nullptr;
  if (!rune_gl_texture_start_warmup(texture, static_cast<uint32_t>(tier),
                                    &progress, &active, &error)) {
    return FL_METHOD_RESPONSE(fl_method_error_response_new(
        "WARMUP_FAILED",
        error != nullptr ? error->message : "Failed to start warmup", nullptr));
  }

  if (active) {
    fl_texture_registrar_mark_texture_frame_available(self->texture_registrar,
                                                      FL_TEXTURE(texture));
  }

  g_autoptr(FlValue) result = make_warmup_progress_value(progress, active);
  return FL_METHOD_RESPONSE(fl_method_success_response_new(result));
}

static FlMethodResponse* handle_get_warmup_progress(RuneGlTexturePlugin* self,
                                                    FlValue* args) {
  int64_t texture_id = -1;
  if (!lookup_int(args, "textureId", &texture_id)) {
    return FL_METHOD_RESPONSE(fl_method_error_response_new(
        "INVALID_ARGS", "getWarmupProgress requires textureId", nullptr));
  }

  auto* texture = static_cast<RuneGlTexture*>(
      g_hash_table_lookup(self->textures, &texture_id));
  if (texture == nullptr) {
    return FL_METHOD_RESPONSE(fl_method_success_response_new(nullptr));
  }

  RuneGlWarmupProgress progress{};
  gboolean active = FALSE;
  if (!rune_gl_texture_get_warmup_progress(texture, &progress, &active)) {
    return FL_METHOD_RESPONSE(fl_method_success_response_new(nullptr));
  }

  g_autoptr(FlValue) result = make_warmup_progress_value(progress, active);
  return FL_METHOD_RESPONSE(fl_method_success_response_new(result));
}

static FlMethodResponse* handle_mark_frame_available(RuneGlTexturePlugin* self,
                                                     FlValue* args) {
  int64_t texture_id = -1;
  if (!lookup_int(args, "textureId", &texture_id)) {
    return FL_METHOD_RESPONSE(fl_method_error_response_new(
        "INVALID_ARGS", "markFrameAvailable requires textureId", nullptr));
  }

  auto* texture = static_cast<RuneGlTexture*>(
      g_hash_table_lookup(self->textures, &texture_id));
  if (texture == nullptr) {
    return FL_METHOD_RESPONSE(fl_method_success_response_new(nullptr));
  }

  fl_texture_registrar_mark_texture_frame_available(self->texture_registrar,
                                                    FL_TEXTURE(texture));
  return FL_METHOD_RESPONSE(fl_method_success_response_new(nullptr));
}

struct PendingUnregister {
  gint ref_count;
  GWeakRef plugin_ref;
  GWeakRef texture_ref;
  int64_t texture_id;
  guint timeout_id;
  gboolean finished;
};

static PendingUnregister* pending_unregister_ref(PendingUnregister* ctx) {
  g_atomic_int_inc(&ctx->ref_count);
  return ctx;
}

static void pending_unregister_unref(gpointer data) {
  auto* ctx = static_cast<PendingUnregister*>(data);
  if (g_atomic_int_dec_and_test(&ctx->ref_count)) {
    g_weak_ref_clear(&ctx->plugin_ref);
    g_weak_ref_clear(&ctx->texture_ref);
    g_free(ctx);
  }
}

static void complete_pending_unregister_on_main(PendingUnregister* ctx,
                                                RuneGlTexture* texture_opt) {
  if (ctx->finished) {
    return;
  }
  ctx->finished = TRUE;

  if (ctx->timeout_id != 0) {
    guint id = ctx->timeout_id;
    ctx->timeout_id = 0;
    g_source_remove(id);
  }

  auto* plugin =
      static_cast<RuneGlTexturePlugin*>(g_weak_ref_get(&ctx->plugin_ref));
  if (plugin != nullptr) {
    RuneGlTexture* texture = texture_opt != nullptr
                                 ? RUNE_GL_TEXTURE(g_object_ref(texture_opt))
                                 : static_cast<RuneGlTexture*>(
                                       g_weak_ref_get(&ctx->texture_ref));
    if (texture != nullptr) {
      if (plugin->texture_registrar != nullptr) {
        fl_texture_registrar_unregister_texture(plugin->texture_registrar,
                                                FL_TEXTURE(texture));
      }
      g_object_unref(texture);
    }
    if (plugin->textures != nullptr) {
      g_hash_table_remove(plugin->textures, &ctx->texture_id);
    }
    g_object_unref(plugin);
  }
}

static void finish_texture_unregister_on_main(RuneGlTexture* texture,
                                              gpointer user_data) {
  auto* ctx = static_cast<PendingUnregister*>(user_data);
  complete_pending_unregister_on_main(ctx, texture);
}

static gboolean timeout_texture_unregister_on_main(gpointer user_data) {
  auto* ctx = static_cast<PendingUnregister*>(user_data);
  ctx->timeout_id = 0;
  complete_pending_unregister_on_main(ctx, nullptr);
  return G_SOURCE_REMOVE;
}

static FlMethodResponse* handle_dispose(RuneGlTexturePlugin* self,
                                        FlValue* args) {
  int64_t texture_id = -1;
  if (!lookup_int(args, "textureId", &texture_id)) {
    return FL_METHOD_RESPONSE(fl_method_error_response_new(
        "INVALID_ARGS", "dispose requires textureId", nullptr));
  }

  auto* texture = static_cast<RuneGlTexture*>(
      g_hash_table_lookup(self->textures, &texture_id));
  if (texture != nullptr) {
    // Defer GL resource destruction to the raster thread via one final
    // populate() call while keeping our strong reference in self->textures.
    // Schedule a 200ms fallback timeout on the main loop in case Flutter has
    // already unmounted TextureLayer and never invokes populate() again.
    auto* ctx = g_new0(PendingUnregister, 1);
    ctx->ref_count = 1;
    g_weak_ref_init(&ctx->plugin_ref, self);
    g_weak_ref_init(&ctx->texture_ref, texture);
    ctx->texture_id = texture_id;
    ctx->timeout_id = 0;
    ctx->finished = FALSE;
    if (rune_gl_texture_request_destroy(texture,
                                        finish_texture_unregister_on_main, ctx,
                                        pending_unregister_unref)) {
      ctx->timeout_id = g_timeout_add_full(
          G_PRIORITY_DEFAULT, 200, timeout_texture_unregister_on_main,
          pending_unregister_ref(ctx), pending_unregister_unref);
      fl_texture_registrar_mark_texture_frame_available(self->texture_registrar,
                                                        FL_TEXTURE(texture));
    }
  }
  return FL_METHOD_RESPONSE(fl_method_success_response_new(nullptr));
}

static void method_call_cb(FlMethodChannel* /*channel*/,
                           FlMethodCall* method_call,
                           gpointer user_data) {
  RuneGlTexturePlugin* self =
      reinterpret_cast<RuneGlTexturePlugin*>(user_data);

  const gchar* method = fl_method_call_get_name(method_call);
  FlValue* args = fl_method_call_get_args(method_call);

  g_autoptr(FlMethodResponse) response = nullptr;
  if (strcmp(method, "create") == 0) {
    response = handle_create(self, args);
  } else if (strcmp(method, "resize") == 0) {
    response = handle_resize(self, args);
  } else if (strcmp(method, "setScene") == 0) {
    response = handle_set_scene(self, args);
  } else if (strcmp(method, "markFrameAvailable") == 0) {
    response = handle_mark_frame_available(self, args);
  } else if (strcmp(method, "startWarmup") == 0) {
    response = handle_start_warmup(self, args);
  } else if (strcmp(method, "getWarmupProgress") == 0) {
    response = handle_get_warmup_progress(self, args);
  } else if (strcmp(method, "dispose") == 0) {
    response = handle_dispose(self, args);
  } else {
    response = FL_METHOD_RESPONSE(fl_method_not_implemented_response_new());
  }

  g_autoptr(GError) error = nullptr;
  if (!fl_method_call_respond(method_call, response, &error)) {
    g_warning("Failed to respond to rune_gl_texture method call: %s",
              error->message);
  }
}

static void rune_gl_texture_plugin_dispose(GObject* object) {
  RuneGlTexturePlugin* self = reinterpret_cast<RuneGlTexturePlugin*>(object);

  if (self->textures != nullptr) {
    GHashTableIter iter;
    gpointer key = nullptr;
    gpointer value = nullptr;
    g_hash_table_iter_init(&iter, self->textures);
    while (g_hash_table_iter_next(&iter, &key, &value)) {
      auto* tex = RUNE_GL_TEXTURE(value);
      rune_gl_texture_request_destroy(tex, nullptr, nullptr, nullptr);
      if (self->texture_registrar != nullptr) {
        fl_texture_registrar_unregister_texture(self->texture_registrar,
                                                FL_TEXTURE(tex));
      }
    }
    g_hash_table_destroy(self->textures);
    self->textures = nullptr;
  }

  g_clear_object(&self->channel);
  g_clear_object(&self->texture_registrar);
  g_clear_object(&self->registrar);

  G_OBJECT_CLASS(rune_gl_texture_plugin_parent_class)->dispose(object);
}

static void rune_gl_texture_plugin_class_init(RuneGlTexturePluginClass* klass) {
  G_OBJECT_CLASS(klass)->dispose = rune_gl_texture_plugin_dispose;
}

static void rune_gl_texture_plugin_init(RuneGlTexturePlugin* self) {
  self->registrar = nullptr;
  self->texture_registrar = nullptr;
  self->channel = nullptr;
  self->textures = g_hash_table_new_full(g_int64_hash, g_int64_equal, g_free,
                                         g_object_unref);
}

void rune_gl_texture_plugin_register_with_registrar(
    FlPluginRegistrar* registrar) {
  RuneGlTexturePlugin* plugin = reinterpret_cast<RuneGlTexturePlugin*>(
      g_object_new(rune_gl_texture_plugin_get_type(), nullptr));

  plugin->registrar = FL_PLUGIN_REGISTRAR(g_object_ref(registrar));
  plugin->texture_registrar = FL_TEXTURE_REGISTRAR(
      g_object_ref(fl_plugin_registrar_get_texture_registrar(registrar)));

  g_autoptr(FlStandardMethodCodec) codec = fl_standard_method_codec_new();
  plugin->channel =
      fl_method_channel_new(fl_plugin_registrar_get_messenger(registrar),
                            kChannelName, FL_METHOD_CODEC(codec));
  fl_method_channel_set_method_call_handler(
      plugin->channel, method_call_cb, g_object_ref(plugin), g_object_unref);

  g_object_unref(plugin);
}
