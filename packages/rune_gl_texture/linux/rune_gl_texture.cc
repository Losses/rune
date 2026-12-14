#include "rune_gl_texture.h"

#include <EGL/egl.h>
#include <GLES2/gl2.h>
#include <dlfcn.h>

namespace {

using GetProcAddrFn = const void* (*)(const char*);
using RuneGlCreateFn = void* (*)(const char*, const char*, const char*);
using RuneGlDestroyFn = void (*)(void*, GetProcAddrFn);
using RuneGlSetSceneFn = int32_t (*)(void*, const char*);
using RuneGlRenderFn = int32_t (*)(void*, uint32_t, uint32_t, GetProcAddrFn,
                                   uint32_t*);

struct HubSymbols {
  void* handle = nullptr;
  RuneGlCreateFn create = nullptr;
  RuneGlDestroyFn destroy = nullptr;
  RuneGlSetSceneFn set_scene = nullptr;
  RuneGlRenderFn render = nullptr;
};

const void* resolve_gl_proc_addr(const char* name) {
  if (name == nullptr) {
    return nullptr;
  }
  auto proc = reinterpret_cast<const void*>(eglGetProcAddress(name));
  if (proc != nullptr) {
    return proc;
  }
  return dlsym(RTLD_DEFAULT, name);
}

bool load_hub_symbols(HubSymbols* out, GError** error) {
  void* handle = dlopen("libhub.so", RTLD_LAZY | RTLD_NOLOAD);
  if (handle == nullptr) {
    handle = dlopen("libhub.so", RTLD_LAZY);
  }
  void* sym_source = handle != nullptr ? handle : RTLD_DEFAULT;

  auto create_fn =
      reinterpret_cast<RuneGlCreateFn>(dlsym(sym_source, "rune_gl_create"));
  auto destroy_fn =
      reinterpret_cast<RuneGlDestroyFn>(dlsym(sym_source, "rune_gl_destroy"));
  auto set_scene_fn = reinterpret_cast<RuneGlSetSceneFn>(
      dlsym(sym_source, "rune_gl_set_scene"));
  auto render_fn =
      reinterpret_cast<RuneGlRenderFn>(dlsym(sym_source, "rune_gl_render"));

  if (create_fn == nullptr || destroy_fn == nullptr ||
      set_scene_fn == nullptr || render_fn == nullptr) {
    if (handle != nullptr) {
      dlclose(handle);
    }
    g_set_error(error, g_quark_from_static_string("rune_gl_texture"), 1,
                "Failed to resolve rune_gl_* FFI symbols from libhub.so: %s",
                dlerror());
    return false;
  }

  out->handle = handle;
  out->create = create_fn;
  out->destroy = destroy_fn;
  out->set_scene = set_scene_fn;
  out->render = render_fn;
  return true;
}

}  // namespace

struct _RuneGlTexture {
  FlTextureGL parent_instance;

  GMutex mutex;
  GCond populate_cond;
  gboolean in_populate;
  HubSymbols syms;
  void* renderer;
  uint32_t width;
  uint32_t height;
  gchar* pending_scene_id;
  gboolean pending_destroy;
  gboolean destroy_idle_posted;
  RuneGlTextureDestroyCallback on_destroyed_cb;
  gpointer on_destroyed_data;
  GDestroyNotify on_destroyed_notify;
};

G_DEFINE_TYPE(RuneGlTexture, rune_gl_texture, fl_texture_gl_get_type())

static gboolean dispatch_destroyed_on_main(gpointer data) {
  RuneGlTexture* self = RUNE_GL_TEXTURE(data);

  g_mutex_lock(&self->mutex);
  RuneGlTextureDestroyCallback cb = self->on_destroyed_cb;
  gpointer cb_data = self->on_destroyed_data;
  GDestroyNotify cb_notify = self->on_destroyed_notify;
  self->on_destroyed_cb = nullptr;
  self->on_destroyed_data = nullptr;
  self->on_destroyed_notify = nullptr;
  g_mutex_unlock(&self->mutex);

  if (cb != nullptr) {
    cb(self, cb_data);
  }
  if (cb_notify != nullptr) {
    cb_notify(cb_data);
  }

  g_object_unref(self);
  return G_SOURCE_REMOVE;
}

static gboolean rune_gl_texture_populate(FlTextureGL* texture,
                                         uint32_t* target,
                                         uint32_t* name,
                                         uint32_t* width,
                                         uint32_t* height,
                                         GError** error) {
  RuneGlTexture* self = RUNE_GL_TEXTURE(texture);

  struct PopulateGuard {
    RuneGlTexture* tex;
    ~PopulateGuard() {
      g_mutex_lock(&tex->mutex);
      tex->in_populate = FALSE;
      g_cond_broadcast(&tex->populate_cond);
      g_mutex_unlock(&tex->mutex);
    }
  };

  // Snapshot shared state under mutex, then release the lock before invoking
  // GL / shader compilation / teardown so the GTK UI thread never stalls.
  g_mutex_lock(&self->mutex);
  self->in_populate = TRUE;
  gboolean pending_destroy = self->pending_destroy;
  uint32_t req_w = self->width < 2 ? 2 : self->width;
  uint32_t req_h = self->height < 2 ? 2 : self->height;
  gchar* scene_id = self->pending_scene_id;
  self->pending_scene_id = nullptr;
  void* renderer = self->renderer;
  RuneGlSetSceneFn set_scene_fn = self->syms.set_scene;
  RuneGlRenderFn render_fn = self->syms.render;
  RuneGlDestroyFn destroy_fn = self->syms.destroy;
  gboolean should_post_idle = FALSE;

  if (pending_destroy) {
    // Claim sole ownership of renderer teardown on the raster thread.
    self->renderer = nullptr;
    if (!self->destroy_idle_posted) {
      self->destroy_idle_posted = TRUE;
      should_post_idle = TRUE;
    }
  }
  g_mutex_unlock(&self->mutex);

  PopulateGuard populate_guard{self};

  if (pending_destroy) {
    g_free(scene_id);
    if (renderer != nullptr && destroy_fn != nullptr) {
      destroy_fn(renderer, &resolve_gl_proc_addr);
    }
    if (should_post_idle) {
      g_idle_add(dispatch_destroyed_on_main, g_object_ref(self));
    }
    return FALSE;
  }

  if (renderer == nullptr || render_fn == nullptr) {
    g_free(scene_id);
    g_set_error(error, g_quark_from_static_string("rune_gl_texture"), 2,
                "RuneGlTexture has been disposed");
    return FALSE;
  }

  if (scene_id != nullptr) {
    int32_t set_rc =
        set_scene_fn != nullptr ? set_scene_fn(renderer, scene_id) : -1;
    if (set_rc != 0) {
      g_set_error(error, g_quark_from_static_string("rune_gl_texture"), 7,
                  "rune_gl_set_scene('%s') failed (rc=%d)", scene_id, set_rc);
      g_free(scene_id);
      return FALSE;
    }
    g_free(scene_id);
  }

  uint32_t tex_id = 0;
  int32_t rc = render_fn(renderer, req_w, req_h, &resolve_gl_proc_addr, &tex_id);
  if (rc != 0 || tex_id == 0) {
    g_set_error(error, g_quark_from_static_string("rune_gl_texture"), 3,
                "rune_gl_render failed (rc=%d, tex_id=%u)", rc, tex_id);
    return FALSE;
  }

  *target = GL_TEXTURE_2D;
  *name = tex_id;
  *width = req_w;
  *height = req_h;
  return TRUE;
}

static void rune_gl_texture_dispose(GObject* object) {
  RuneGlTexture* self = RUNE_GL_TEXTURE(object);

  g_mutex_lock(&self->mutex);
  self->pending_destroy = TRUE;
  while (self->in_populate) {
    g_cond_wait(&self->populate_cond, &self->mutex);
  }
  void* renderer = self->renderer;
  self->renderer = nullptr;
  RuneGlDestroyFn destroy_fn = self->syms.destroy;
  void* dl_handle = self->syms.handle;
  self->syms.handle = nullptr;
  gchar* scene_id = self->pending_scene_id;
  self->pending_scene_id = nullptr;
  gpointer cb_data = self->on_destroyed_data;
  GDestroyNotify cb_notify = self->on_destroyed_notify;
  self->on_destroyed_cb = nullptr;
  self->on_destroyed_data = nullptr;
  self->on_destroyed_notify = nullptr;
  g_mutex_unlock(&self->mutex);

  g_free(scene_id);
  if (cb_notify != nullptr) {
    cb_notify(cb_data);
  }
  // Fallback teardown if the window/engine closed before a final populate().
  if (renderer != nullptr && destroy_fn != nullptr) {
    GetProcAddrFn loader = eglGetCurrentContext() != EGL_NO_CONTEXT
                               ? &resolve_gl_proc_addr
                               : nullptr;
    destroy_fn(renderer, loader);
  }
  if (dl_handle != nullptr) {
    dlclose(dl_handle);
  }

  G_OBJECT_CLASS(rune_gl_texture_parent_class)->dispose(object);
}

static void rune_gl_texture_finalize(GObject* object) {
  RuneGlTexture* self = RUNE_GL_TEXTURE(object);
  g_cond_clear(&self->populate_cond);
  g_mutex_clear(&self->mutex);
  G_OBJECT_CLASS(rune_gl_texture_parent_class)->finalize(object);
}

static void rune_gl_texture_class_init(RuneGlTextureClass* klass) {
  FL_TEXTURE_GL_CLASS(klass)->populate = rune_gl_texture_populate;
  G_OBJECT_CLASS(klass)->dispose = rune_gl_texture_dispose;
  G_OBJECT_CLASS(klass)->finalize = rune_gl_texture_finalize;
}

static void rune_gl_texture_init(RuneGlTexture* self) {
  g_mutex_init(&self->mutex);
  g_cond_init(&self->populate_cond);
  self->in_populate = FALSE;
  self->syms = HubSymbols{};
  self->renderer = nullptr;
  self->width = 2;
  self->height = 2;
  self->pending_scene_id = nullptr;
  self->pending_destroy = FALSE;
  self->destroy_idle_posted = FALSE;
  self->on_destroyed_cb = nullptr;
  self->on_destroyed_data = nullptr;
  self->on_destroyed_notify = nullptr;
}

RuneGlTexture* rune_gl_texture_new(uint32_t width,
                                   uint32_t height,
                                   const char* shader_dir,
                                   const char* asset_dir,
                                   const char* cache_dir,
                                   const char* scene_id,
                                   GError** error) {
  HubSymbols syms{};
  if (!load_hub_symbols(&syms, error)) {
    return nullptr;
  }

  void* renderer = syms.create(shader_dir, asset_dir, cache_dir);
  if (renderer == nullptr) {
    if (syms.handle != nullptr) {
      dlclose(syms.handle);
    }
    g_set_error(error, g_quark_from_static_string("rune_gl_texture"), 4,
                "rune_gl_create returned null");
    return nullptr;
  }

  if (scene_id != nullptr && scene_id[0] != '\0') {
    int32_t rc = syms.set_scene(renderer, scene_id);
    if (rc != 0) {
      syms.destroy(renderer, nullptr);
      if (syms.handle != nullptr) {
        dlclose(syms.handle);
      }
      g_set_error(error, g_quark_from_static_string("rune_gl_texture"), 5,
                  "rune_gl_set_scene('%s') failed (rc=%d)", scene_id, rc);
      return nullptr;
    }
  }

  RuneGlTexture* self =
      RUNE_GL_TEXTURE(g_object_new(rune_gl_texture_get_type(), nullptr));
  self->syms = syms;
  self->renderer = renderer;
  self->width = width < 2 ? 2 : width;
  self->height = height < 2 ? 2 : height;
  self->pending_scene_id = nullptr;
  self->pending_destroy = FALSE;
  self->destroy_idle_posted = FALSE;
  return self;
}

void rune_gl_texture_resize(RuneGlTexture* self,
                            uint32_t width,
                            uint32_t height) {
  g_return_if_fail(RUNE_IS_GL_TEXTURE(self));
  g_mutex_lock(&self->mutex);
  self->width = width < 2 ? 2 : width;
  self->height = height < 2 ? 2 : height;
  g_mutex_unlock(&self->mutex);
}

gboolean rune_gl_texture_set_scene(RuneGlTexture* self,
                                   const char* scene_id,
                                   GError** error) {
  g_return_val_if_fail(RUNE_IS_GL_TEXTURE(self), FALSE);
  if (scene_id == nullptr || scene_id[0] == '\0') {
    g_set_error(error, g_quark_from_static_string("rune_gl_texture"), 7,
                "scene_id must be non-empty");
    return FALSE;
  }
  g_mutex_lock(&self->mutex);
  if (self->pending_destroy || self->renderer == nullptr ||
      self->syms.set_scene == nullptr) {
    g_mutex_unlock(&self->mutex);
    g_set_error(error, g_quark_from_static_string("rune_gl_texture"), 6,
                "RuneGlTexture is disposed");
    return FALSE;
  }
  g_free(self->pending_scene_id);
  self->pending_scene_id = g_strdup(scene_id);
  g_mutex_unlock(&self->mutex);
  return TRUE;
}

gboolean rune_gl_texture_request_destroy(
    RuneGlTexture* self,
    RuneGlTextureDestroyCallback on_destroyed,
    gpointer user_data,
    GDestroyNotify destroy_notify) {
  g_return_val_if_fail(RUNE_IS_GL_TEXTURE(self), FALSE);
  g_mutex_lock(&self->mutex);
  if (self->pending_destroy) {
    g_mutex_unlock(&self->mutex);
    if (destroy_notify != nullptr) {
      destroy_notify(user_data);
    }
    return FALSE;
  }
  self->pending_destroy = TRUE;
  self->on_destroyed_cb = on_destroyed;
  self->on_destroyed_data = user_data;
  self->on_destroyed_notify = destroy_notify;
  g_mutex_unlock(&self->mutex);
  return TRUE;
}
