#include "rune_gl_texture.h"

#include <EGL/egl.h>
#include <GLES2/gl2.h>
#include <cstring>
#include <dlfcn.h>

#ifndef GL_PIXEL_UNPACK_BUFFER
#define GL_PIXEL_UNPACK_BUFFER 0x88EC
#endif
#ifndef GL_PIXEL_UNPACK_BUFFER_BINDING
#define GL_PIXEL_UNPACK_BUFFER_BINDING 0x88EF
#endif
#ifndef GL_UNPACK_ROW_LENGTH
#define GL_UNPACK_ROW_LENGTH 0x0CF2
#endif
#ifndef GL_UNPACK_SKIP_ROWS
#define GL_UNPACK_SKIP_ROWS 0x0CF3
#endif
#ifndef GL_UNPACK_SKIP_PIXELS
#define GL_UNPACK_SKIP_PIXELS 0x0CF4
#endif

namespace {

using GetProcAddrFn = const void* (*)(const char*);
using RuneGlCreateFn = void* (*)(const char*, const char*, const char*);
using RuneGlDestroyFn = void (*)(void*, GetProcAddrFn);
using RuneGlSetSceneFn = int32_t (*)(void*, const char*);
using RuneGlRenderFn = int32_t (*)(void*, uint32_t, uint32_t, GetProcAddrFn,
                                   uint32_t*);
using RuneGlWarmupBeginFn = int32_t (*)(void*, uint32_t, RuneGlWarmupProgress*);
using RuneGlWarmupStepFn = int32_t (*)(void*,
                                       GetProcAddrFn,
                                       RuneGlWarmupProgress*);
using RuneGlWarmupGetProgressFn = int32_t (*)(const void*,
                                              RuneGlWarmupProgress*);

struct HubSymbols {
  void* handle = nullptr;
  RuneGlCreateFn create = nullptr;
  RuneGlDestroyFn destroy = nullptr;
  RuneGlSetSceneFn set_scene = nullptr;
  RuneGlRenderFn render = nullptr;
  RuneGlWarmupBeginFn warmup_begin = nullptr;
  RuneGlWarmupStepFn warmup_step = nullptr;
  RuneGlWarmupGetProgressFn warmup_get_progress = nullptr;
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
  out->warmup_begin = reinterpret_cast<RuneGlWarmupBeginFn>(
      dlsym(sym_source, "rune_gl_warmup_begin"));
  out->warmup_step = reinterpret_cast<RuneGlWarmupStepFn>(
      dlsym(sym_source, "rune_gl_warmup_step"));
  out->warmup_get_progress = reinterpret_cast<RuneGlWarmupGetProgressFn>(
      dlsym(sym_source, "rune_gl_warmup_get_progress"));
  return true;
}

uint32_t clamp_dim(uint32_t value) {
  if (value < 2u) {
    return 2u;
  }
  if (value > 8192u) {
    return 8192u;
  }
  return value & ~1u;
}

bool has_es3_unpack_state() {
  const char* version = reinterpret_cast<const char*>(glGetString(GL_VERSION));
  if (version == nullptr) {
    return false;
  }
  const char* es = std::strstr(version, "OpenGL ES ");
  if (es != nullptr) {
    return es[10] >= '3' && es[10] <= '9';
  }
  const char* p = version;
  if (*p < '0' || *p > '9') {
    return false;
  }
  int major = 0;
  while (*p >= '0' && *p <= '9') {
    major = major * 10 + (*p - '0');
    ++p;
  }
  int minor = 0;
  if (*p == '.') {
    ++p;
    while (*p >= '0' && *p <= '9') {
      minor = minor * 10 + (*p - '0');
      ++p;
    }
  }
  return major > 2 || (major == 2 && minor >= 1);
}

GLuint ensure_black_placeholder_tex(GLuint* tex_slot) {
  if (*tex_slot != 0) {
    return *tex_slot;
  }
  GLuint tex = 0;
  glGenTextures(1, &tex);
  if (tex != 0) {
    GLint prev_tex = 0;
    GLint prev_unpack_alignment = 4;
    glGetIntegerv(GL_TEXTURE_BINDING_2D, &prev_tex);
    glGetIntegerv(GL_UNPACK_ALIGNMENT, &prev_unpack_alignment);

    const bool es3_unpack = has_es3_unpack_state();
    GLint prev_pbo = 0;
    GLint prev_row_length = 0;
    GLint prev_skip_rows = 0;
    GLint prev_skip_pixels = 0;
    if (es3_unpack) {
      glGetIntegerv(GL_PIXEL_UNPACK_BUFFER_BINDING, &prev_pbo);
      glGetIntegerv(GL_UNPACK_ROW_LENGTH, &prev_row_length);
      glGetIntegerv(GL_UNPACK_SKIP_ROWS, &prev_skip_rows);
      glGetIntegerv(GL_UNPACK_SKIP_PIXELS, &prev_skip_pixels);
      if (prev_pbo != 0) {
        glBindBuffer(GL_PIXEL_UNPACK_BUFFER, 0);
      }
      if (prev_row_length != 0) {
        glPixelStorei(GL_UNPACK_ROW_LENGTH, 0);
      }
      if (prev_skip_rows != 0) {
        glPixelStorei(GL_UNPACK_SKIP_ROWS, 0);
      }
      if (prev_skip_pixels != 0) {
        glPixelStorei(GL_UNPACK_SKIP_PIXELS, 0);
      }
    }
    if (prev_unpack_alignment != 1) {
      glPixelStorei(GL_UNPACK_ALIGNMENT, 1);
    }

    glBindTexture(GL_TEXTURE_2D, tex);
    const uint8_t black[4] = {0, 0, 0, 255};
    glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_NEAREST);
    glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_NEAREST);
    glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_S, GL_CLAMP_TO_EDGE);
    glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_T, GL_CLAMP_TO_EDGE);
    glTexImage2D(GL_TEXTURE_2D, 0, GL_RGBA, 1, 1, 0, GL_RGBA, GL_UNSIGNED_BYTE,
                 black);

    glBindTexture(GL_TEXTURE_2D, static_cast<GLuint>(prev_tex));
    if (prev_unpack_alignment != 1) {
      glPixelStorei(GL_UNPACK_ALIGNMENT, prev_unpack_alignment);
    }
    if (es3_unpack) {
      if (prev_skip_pixels != 0) {
        glPixelStorei(GL_UNPACK_SKIP_PIXELS, prev_skip_pixels);
      }
      if (prev_skip_rows != 0) {
        glPixelStorei(GL_UNPACK_SKIP_ROWS, prev_skip_rows);
      }
      if (prev_row_length != 0) {
        glPixelStorei(GL_UNPACK_ROW_LENGTH, prev_row_length);
      }
      if (prev_pbo != 0) {
        glBindBuffer(GL_PIXEL_UNPACK_BUFFER, static_cast<GLuint>(prev_pbo));
      }
    }
    *tex_slot = tex;
  }
  return *tex_slot;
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
  gboolean warmup_begin_pending;
  uint32_t pending_warmup_tier;
  gboolean warmup_active;
  gboolean warmup_has_progress;
  RuneGlWarmupProgress warmup_progress;
  GLuint warmup_placeholder_tex;
  uint32_t last_tex_id;
  uint32_t last_width;
  uint32_t last_height;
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
  uint32_t req_w = clamp_dim(self->width);
  uint32_t req_h = clamp_dim(self->height);
  gchar* scene_id = self->pending_scene_id;
  self->pending_scene_id = nullptr;
  gboolean warmup_begin_pending = self->warmup_begin_pending;
  uint32_t warmup_tier = self->pending_warmup_tier;
  self->warmup_begin_pending = FALSE;
  gboolean warmup_active = self->warmup_active;
  void* renderer = self->renderer;
  RuneGlSetSceneFn set_scene_fn = self->syms.set_scene;
  RuneGlRenderFn render_fn = self->syms.render;
  RuneGlDestroyFn destroy_fn = self->syms.destroy;
  RuneGlWarmupBeginFn warmup_begin_fn = self->syms.warmup_begin;
  RuneGlWarmupStepFn warmup_step_fn = self->syms.warmup_step;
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
    if (self->warmup_placeholder_tex != 0) {
      glDeleteTextures(1, &self->warmup_placeholder_tex);
      self->warmup_placeholder_tex = 0;
    }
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

  if (warmup_active) {
    RuneGlWarmupProgress progress{};
    if (warmup_begin_pending && warmup_begin_fn != nullptr) {
      warmup_begin_fn(renderer, warmup_tier, &progress);
    }
    if (warmup_step_fn != nullptr) {
      int32_t step_rc =
          warmup_step_fn(renderer, &resolve_gl_proc_addr, &progress);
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

    gboolean done = progress.is_complete != 0;
    g_mutex_lock(&self->mutex);
    self->warmup_progress = progress;
    self->warmup_has_progress = TRUE;
    if (done && !self->warmup_begin_pending) {
      self->warmup_active = FALSE;
    }
    g_mutex_unlock(&self->mutex);

    if (!done) {
      GLuint placeholder =
          ensure_black_placeholder_tex(&self->warmup_placeholder_tex);
      if (placeholder != 0) {
        *target = GL_TEXTURE_2D;
        *name = placeholder;
        *width = 1;
        *height = 1;
        return TRUE;
      }
      return FALSE;
    }
  }

  uint32_t tex_id = 0;
  int32_t rc = render_fn(renderer, req_w, req_h, &resolve_gl_proc_addr, &tex_id);
  if (rc == 0) {
    // T0 AB-frame Phase A completed offscreen render and flushed; preserve the
    // previous presented texture across same-size ticks and setScene until
    // Phase B presents on the next VSync. On a dimension change, Phase A may
    // have destroyed or recycled the previous FBO texture, so clear
    // last_tex_id and return the 1x1 black placeholder instead.
    if (self->last_tex_id != 0 && req_w == self->last_width &&
        req_h == self->last_height) {
      *target = GL_TEXTURE_2D;
      *name = self->last_tex_id;
      *width = self->last_width;
      *height = self->last_height;
      return TRUE;
    }
    if (req_w != self->last_width || req_h != self->last_height) {
      self->last_tex_id = 0;
      self->last_width = 0;
      self->last_height = 0;
    }
    GLuint placeholder =
        ensure_black_placeholder_tex(&self->warmup_placeholder_tex);
    if (placeholder != 0) {
      *target = GL_TEXTURE_2D;
      *name = placeholder;
      *width = 1;
      *height = 1;
      return TRUE;
    }
    return FALSE;
  }
  if (rc != 1 || tex_id == 0) {
    g_set_error(error, g_quark_from_static_string("rune_gl_texture"), 3,
                "rune_gl_render failed (rc=%d, tex_id=%u)", rc, tex_id);
    return FALSE;
  }

  self->last_tex_id = tex_id;
  self->last_width = req_w;
  self->last_height = req_h;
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
  GLuint placeholder_tex = self->warmup_placeholder_tex;
  self->warmup_placeholder_tex = 0;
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
  if (placeholder_tex != 0 && eglGetCurrentContext() != EGL_NO_CONTEXT) {
    glDeleteTextures(1, &placeholder_tex);
  }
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
  self->warmup_begin_pending = FALSE;
  self->pending_warmup_tier = 2;
  self->warmup_active = FALSE;
  self->warmup_has_progress = FALSE;
  self->warmup_progress = RuneGlWarmupProgress{0, 0, 0.0f, -1.0f, -1, 0};
  self->warmup_placeholder_tex = 0;
  self->last_tex_id = 0;
  self->last_width = 0;
  self->last_height = 0;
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
  self->width = clamp_dim(width);
  self->height = clamp_dim(height);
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
  self->width = clamp_dim(width);
  self->height = clamp_dim(height);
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

gboolean rune_gl_texture_start_warmup(RuneGlTexture* self,
                                      uint32_t tier,
                                      RuneGlWarmupProgress* out_progress,
                                      gboolean* out_active,
                                      GError** error) {
  g_return_val_if_fail(RUNE_IS_GL_TEXTURE(self), FALSE);
  if (tier > 3) {
    g_set_error(error, g_quark_from_static_string("rune_gl_texture"), 8,
                "Invalid warmup tier %u (expected 0..=3)", tier);
    return FALSE;
  }

  g_mutex_lock(&self->mutex);
  if (self->pending_destroy || self->renderer == nullptr) {
    g_mutex_unlock(&self->mutex);
    g_set_error(error, g_quark_from_static_string("rune_gl_texture"), 6,
                "RuneGlTexture is disposed");
    return FALSE;
  }

  if (self->syms.warmup_begin == nullptr || self->syms.warmup_step == nullptr) {
    RuneGlWarmupProgress done{0, 0, 1.0f, 0.0f, -1, 1};
    self->warmup_active = FALSE;
    self->warmup_begin_pending = FALSE;
    self->warmup_has_progress = TRUE;
    self->warmup_progress = done;
    g_mutex_unlock(&self->mutex);
    if (out_progress != nullptr) {
      *out_progress = done;
    }
    if (out_active != nullptr) {
      *out_active = FALSE;
    }
    return TRUE;
  }

  self->pending_warmup_tier = tier;
  self->warmup_begin_pending = TRUE;
  self->warmup_active = TRUE;
  self->warmup_has_progress = TRUE;
  self->warmup_progress =
      RuneGlWarmupProgress{0, tier == 0 ? 9u : 11u, 0.0f, -1.0f, -1, 0};
  RuneGlWarmupProgress snapshot = self->warmup_progress;
  g_mutex_unlock(&self->mutex);

  if (out_progress != nullptr) {
    *out_progress = snapshot;
  }
  if (out_active != nullptr) {
    *out_active = TRUE;
  }
  return TRUE;
}

gboolean rune_gl_texture_get_warmup_progress(
    RuneGlTexture* self,
    RuneGlWarmupProgress* out_progress,
    gboolean* out_active) {
  g_return_val_if_fail(RUNE_IS_GL_TEXTURE(self), FALSE);
  g_mutex_lock(&self->mutex);
  gboolean has_progress = self->warmup_has_progress;
  if (has_progress) {
    if (out_progress != nullptr) {
      *out_progress = self->warmup_progress;
    }
    if (out_active != nullptr) {
      *out_active = self->warmup_active;
    }
  }
  g_mutex_unlock(&self->mutex);
  return has_progress;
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
