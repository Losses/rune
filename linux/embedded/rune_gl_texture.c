// SPDX-License-Identifier: MIT
/*
 * Rune GL Texture Plugin for flutter-pi
 *
 * Bridges packages/rune_gl_texture's "rune_gl_texture" MethodChannel to
 * libhub.so's rune_gl_* FFI entry points and flutter-pi's external OpenGL
 * texture registry.
 */

#define _GNU_SOURCE

#include <dlfcn.h>
#include <errno.h>
#include <pthread.h>
#include <stdatomic.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

#include "config.h"
#include "flutter-pi.h"
#include "platformchannel.h"
#include "pluginregistry.h"
#include "texture_registry.h"
#include "util/logging.h"

#ifdef HAVE_EGL_GLES2
#include "egl.h"
#include "gles.h"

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

#define RUNE_GL_CHANNEL "rune_gl_texture"
#define RUNE_GL_MIN_DIM 2u
#define RUNE_GL_MAX_DIM 8192u
#define RUNE_GL_DISPOSE_FALLBACK_USEC 200000ULL

typedef const void *(*rune_get_proc_addr_fn)(const char *);
typedef void *(*rune_gl_create_fn)(const char *, const char *, const char *);
typedef void (*rune_gl_destroy_fn)(void *, rune_get_proc_addr_fn);
typedef int32_t (*rune_gl_set_scene_fn)(void *, const char *);
typedef int32_t (*rune_gl_render_fn)(void *, uint32_t, uint32_t, rune_get_proc_addr_fn, uint32_t *);

struct rune_hub_symbols {
    void *handle;
    rune_gl_create_fn create;
    rune_gl_destroy_fn destroy;
    rune_gl_set_scene_fn set_scene;
    rune_gl_render_fn render;
};

struct rune_gl_entry {
    atomic_int refcount;
    pthread_mutex_t lock;

    int64_t texture_id;
    struct texture *texture;
    bool texture_destroyed;

    struct rune_hub_symbols syms;
    void *renderer;
    uint32_t width;
    uint32_t height;
    uint32_t last_tex_id;
    uint32_t last_width;
    uint32_t last_height;
    GLuint placeholder_tex;
    char *pending_scene_id;
    bool pending_destroy;
    bool destroy_task_posted;

    struct rune_gl_entry *next;
};

struct rune_gl_plugin {
    struct flutterpi *flutterpi;
    struct rune_gl_entry *entries;
};

static uint64_t monotonic_now_usec(void) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (uint64_t) ts.tv_sec * 1000000ULL + (uint64_t) ts.tv_nsec / 1000ULL;
}

static uint32_t clamp_dim(int64_t value) {
    if (value < (int64_t) RUNE_GL_MIN_DIM) {
        return RUNE_GL_MIN_DIM;
    }
    if (value > (int64_t) RUNE_GL_MAX_DIM) {
        return RUNE_GL_MAX_DIM;
    }
    return ((uint32_t) value) & ~1u;
}

static bool has_es3_unpack_state(void) {
    const char *version = (const char *) glGetString(GL_VERSION);
    if (version == NULL) {
        return false;
    }
    const char *es = strstr(version, "OpenGL ES ");
    if (es != NULL) {
        return es[10] >= '3' && es[10] <= '9';
    }
    const char *p = version;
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

static GLuint ensure_black_placeholder_tex(GLuint *tex_slot) {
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

        bool es3_unpack = has_es3_unpack_state();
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
        static const uint8_t black[4] = {0, 0, 0, 255};
        glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_NEAREST);
        glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_NEAREST);
        glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_S, GL_CLAMP_TO_EDGE);
        glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_T, GL_CLAMP_TO_EDGE);
        glTexImage2D(GL_TEXTURE_2D, 0, GL_RGBA, 1, 1, 0, GL_RGBA, GL_UNSIGNED_BYTE, black);

        glBindTexture(GL_TEXTURE_2D, (GLuint) prev_tex);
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
                glBindBuffer(GL_PIXEL_UNPACK_BUFFER, (GLuint) prev_pbo);
            }
        }
        *tex_slot = tex;
    }
    return *tex_slot;
}

static const void *resolve_gl_proc_addr(const char *name) {
    if (name == NULL) {
        return NULL;
    }
    const void *proc = (const void *) eglGetProcAddress(name);
    if (proc != NULL) {
        return proc;
    }
    return dlsym(RTLD_DEFAULT, name);
}

static bool load_hub_symbols(struct rune_hub_symbols *out, char *err_buf, size_t err_buf_size) {
    memset(out, 0, sizeof(*out));

    void *handle = NULL;
    void *sym_source = RTLD_DEFAULT;

    if (dlsym(RTLD_DEFAULT, "rune_gl_create") == NULL) {
        handle = dlopen("libhub.so", RTLD_LAZY | RTLD_NOLOAD);
        if (handle == NULL) {
            handle = dlopen("libhub.so", RTLD_LAZY);
        }
        if (handle != NULL) {
            sym_source = handle;
        }
    }

    rune_gl_create_fn create_fn = (rune_gl_create_fn) dlsym(sym_source, "rune_gl_create");
    rune_gl_destroy_fn destroy_fn = (rune_gl_destroy_fn) dlsym(sym_source, "rune_gl_destroy");
    rune_gl_set_scene_fn set_scene_fn = (rune_gl_set_scene_fn) dlsym(sym_source, "rune_gl_set_scene");
    rune_gl_render_fn render_fn = (rune_gl_render_fn) dlsym(sym_source, "rune_gl_render");

    if (create_fn == NULL || destroy_fn == NULL || set_scene_fn == NULL || render_fn == NULL) {
        const char *dl_err = dlerror();
        snprintf(
            err_buf,
            err_buf_size,
            "Failed to resolve rune_gl_* FFI symbols from libhub.so: %s",
            dl_err != NULL ? dl_err : "missing symbol"
        );
        if (handle != NULL) {
            dlclose(handle);
        }
        return false;
    }

    out->handle = handle;
    out->create = create_fn;
    out->destroy = destroy_fn;
    out->set_scene = set_scene_fn;
    out->render = render_fn;
    return true;
}

static struct rune_gl_entry *rune_gl_entry_ref(struct rune_gl_entry *entry) {
    atomic_fetch_add_explicit(&entry->refcount, 1, memory_order_relaxed);
    return entry;
}

static void rune_gl_entry_unref(struct rune_gl_entry *entry) {
    if (entry == NULL) {
        return;
    }
    if (atomic_fetch_sub_explicit(&entry->refcount, 1, memory_order_acq_rel) != 1) {
        return;
    }

    if (entry->placeholder_tex != 0) {
        if (eglGetCurrentContext() != EGL_NO_CONTEXT) {
            glDeleteTextures(1, &entry->placeholder_tex);
        }
        entry->placeholder_tex = 0;
    }
    if (entry->renderer != NULL && entry->syms.destroy != NULL) {
        rune_get_proc_addr_fn loader = (eglGetCurrentContext() != EGL_NO_CONTEXT) ? &resolve_gl_proc_addr : NULL;
        entry->syms.destroy(entry->renderer, loader);
        entry->renderer = NULL;
    }
    free(entry->pending_scene_id);
    entry->pending_scene_id = NULL;

    if (entry->syms.handle != NULL) {
        dlclose(entry->syms.handle);
        entry->syms.handle = NULL;
    }

    pthread_mutex_destroy(&entry->lock);
    free(entry);
}

static int on_finish_destroy_on_platform(void *userdata) {
    struct rune_gl_entry *entry = (struct rune_gl_entry *) userdata;
    if (!entry->texture_destroyed) {
        entry->texture_destroyed = true;
        if (entry->texture != NULL) {
            texture_destroy(entry->texture);
            entry->texture = NULL;
        }
        // Drop the ownership reference transferred from the plugin list on dispose.
        rune_gl_entry_unref(entry);
    }
    // Drop this task's reference.
    rune_gl_entry_unref(entry);
    return 0;
}

static void on_unresolved_frame_destroy(void *userdata) {
    rune_gl_entry_unref((struct rune_gl_entry *) userdata);
}

static void on_resolved_frame_destroy(const struct texture_frame *frame, void *userdata) {
    (void) frame;
    rune_gl_entry_unref((struct rune_gl_entry *) userdata);
}

static int on_resolve_texture_frame(size_t fl_width, size_t fl_height, void *userdata, struct texture_frame *frame_out) {
    (void) fl_width;
    (void) fl_height;

    struct rune_gl_entry *entry = (struct rune_gl_entry *) userdata;

    pthread_mutex_lock(&entry->lock);
    bool pending_destroy = entry->pending_destroy;
    uint32_t req_w = entry->width < RUNE_GL_MIN_DIM ? RUNE_GL_MIN_DIM : entry->width;
    uint32_t req_h = entry->height < RUNE_GL_MIN_DIM ? RUNE_GL_MIN_DIM : entry->height;
    char *scene_id = entry->pending_scene_id;
    entry->pending_scene_id = NULL;
    void *renderer = entry->renderer;
    rune_gl_set_scene_fn set_scene_fn = entry->syms.set_scene;
    rune_gl_render_fn render_fn = entry->syms.render;
    rune_gl_destroy_fn destroy_fn = entry->syms.destroy;
    bool should_post_cleanup = false;

    if (pending_destroy) {
        entry->renderer = NULL;
        if (!entry->destroy_task_posted) {
            entry->destroy_task_posted = true;
            should_post_cleanup = true;
        }
    }
    pthread_mutex_unlock(&entry->lock);

    if (pending_destroy) {
        free(scene_id);
        if (entry->placeholder_tex != 0) {
            glDeleteTextures(1, &entry->placeholder_tex);
            entry->placeholder_tex = 0;
        }
        if (renderer != NULL && destroy_fn != NULL) {
            destroy_fn(renderer, &resolve_gl_proc_addr);
        }
        if (should_post_cleanup) {
            struct rune_gl_entry *ref = rune_gl_entry_ref(entry);
            if (flutterpi_post_platform_task(on_finish_destroy_on_platform, ref) != 0) {
                rune_gl_entry_unref(ref);
            }
        }
        return -1;
    }

    if (renderer == NULL || render_fn == NULL) {
        free(scene_id);
        return -1;
    }

    if (scene_id != NULL) {
        int32_t set_rc = (set_scene_fn != NULL) ? set_scene_fn(renderer, scene_id) : -1;
        if (set_rc != 0) {
            LOG_ERROR("[rune_gl_texture] rune_gl_set_scene('%s') failed (rc=%d)\n", scene_id, set_rc);
            free(scene_id);
            return -1;
        }
        free(scene_id);
    }

    uint32_t tex_id = 0;
    int32_t rc = render_fn(renderer, req_w, req_h, &resolve_gl_proc_addr, &tex_id);
    if (rc == 0) {
        // T0 AB-frame Phase A completed offscreen render and flushed; preserve
        // the previous presented texture across same-size ticks and setScene
        // until Phase B presents on the next VSync. On a dimension change,
        // Phase A may have destroyed or recycled the previous FBO texture, so
        // clear last_tex_id and return the 1x1 black placeholder instead.
        if (entry->last_tex_id != 0 && req_w == entry->last_width && req_h == entry->last_height) {
            frame_out->gl.target = GL_TEXTURE_2D;
            frame_out->gl.name = entry->last_tex_id;
            frame_out->gl.format = GL_RGBA8_OES;
            frame_out->gl.width = entry->last_width;
            frame_out->gl.height = entry->last_height;
            frame_out->destroy = on_resolved_frame_destroy;
            frame_out->userdata = rune_gl_entry_ref(entry);
            return 0;
        }
        if (req_w != entry->last_width || req_h != entry->last_height) {
            entry->last_tex_id = 0;
            entry->last_width = 0;
            entry->last_height = 0;
        }
        GLuint placeholder = ensure_black_placeholder_tex(&entry->placeholder_tex);
        if (placeholder != 0) {
            frame_out->gl.target = GL_TEXTURE_2D;
            frame_out->gl.name = placeholder;
            frame_out->gl.format = GL_RGBA8_OES;
            frame_out->gl.width = 1;
            frame_out->gl.height = 1;
            frame_out->destroy = on_resolved_frame_destroy;
            frame_out->userdata = rune_gl_entry_ref(entry);
            return 0;
        }
        return -1;
    }
    if (rc != 1 || tex_id == 0) {
        LOG_ERROR("[rune_gl_texture] rune_gl_render failed (rc=%d, tex_id=%u)\n", rc, tex_id);
        return -1;
    }

    entry->last_tex_id = tex_id;
    entry->last_width = req_w;
    entry->last_height = req_h;
    frame_out->gl.target = GL_TEXTURE_2D;
    frame_out->gl.name = tex_id;
    frame_out->gl.format = GL_RGBA8_OES;
    frame_out->gl.width = req_w;
    frame_out->gl.height = req_h;
    frame_out->destroy = on_resolved_frame_destroy;
    frame_out->userdata = rune_gl_entry_ref(entry);
    return 0;
}

static const char *map_get_string(struct std_value *map, const char *key) {
    if (map == NULL || !STDVALUE_IS_MAP(*map)) {
        return NULL;
    }
    struct std_value *val = stdmap_get_str(map, (char *) key);
    if (val == NULL || !STDVALUE_IS_STRING(*val)) {
        return NULL;
    }
    return STDVALUE_AS_STRING(*val);
}

static bool map_get_int(struct std_value *map, const char *key, int64_t *out) {
    if (map == NULL || !STDVALUE_IS_MAP(*map)) {
        return false;
    }
    struct std_value *val = stdmap_get_str(map, (char *) key);
    if (val == NULL || !STDVALUE_IS_INT(*val)) {
        return false;
    }
    *out = STDVALUE_AS_INT(*val);
    return true;
}

static struct rune_gl_entry *find_entry(struct rune_gl_plugin *plugin, int64_t texture_id) {
    for (struct rune_gl_entry *cur = plugin->entries; cur != NULL; cur = cur->next) {
        if (cur->texture_id == texture_id) {
            return cur;
        }
    }
    return NULL;
}

static struct rune_gl_entry *remove_entry(struct rune_gl_plugin *plugin, int64_t texture_id) {
    struct rune_gl_entry **link = &plugin->entries;
    while (*link != NULL) {
        if ((*link)->texture_id == texture_id) {
            struct rune_gl_entry *found = *link;
            *link = found->next;
            found->next = NULL;
            return found;
        }
        link = &(*link)->next;
    }
    return NULL;
}

static void handle_create(
    struct rune_gl_plugin *plugin,
    struct std_value *args,
    const FlutterPlatformMessageResponseHandle *response_handle
) {
    int64_t w = RUNE_GL_MIN_DIM;
    int64_t h = RUNE_GL_MIN_DIM;
    map_get_int(args, "width", &w);
    map_get_int(args, "height", &h);
    const char *shader_dir = map_get_string(args, "shaderDir");
    const char *asset_dir = map_get_string(args, "assetDir");
    const char *cache_dir = map_get_string(args, "cacheDir");
    const char *scene_id = map_get_string(args, "sceneId");

    struct rune_hub_symbols syms;
    char err_buf[256];
    if (!load_hub_symbols(&syms, err_buf, sizeof(err_buf))) {
        LOG_ERROR("[rune_gl_texture] %s\n", err_buf);
        platch_respond_error_std(response_handle, "CREATE_FAILED", err_buf, &STDNULL);
        return;
    }

    void *renderer = syms.create(shader_dir, asset_dir, cache_dir);
    if (renderer == NULL) {
        if (syms.handle != NULL) {
            dlclose(syms.handle);
        }
        platch_respond_error_std(response_handle, "CREATE_FAILED", "rune_gl_create returned null", &STDNULL);
        return;
    }

    if (scene_id != NULL && scene_id[0] != '\0') {
        int32_t rc = syms.set_scene(renderer, scene_id);
        if (rc != 0) {
            syms.destroy(renderer, NULL);
            if (syms.handle != NULL) {
                dlclose(syms.handle);
            }
            snprintf(err_buf, sizeof(err_buf), "rune_gl_set_scene('%s') failed (rc=%d)", scene_id, rc);
            platch_respond_error_std(response_handle, "CREATE_FAILED", err_buf, &STDNULL);
            return;
        }
    }

    struct texture *tex = flutterpi_create_texture(plugin->flutterpi);
    if (tex == NULL) {
        syms.destroy(renderer, NULL);
        if (syms.handle != NULL) {
            dlclose(syms.handle);
        }
        platch_respond_error_std(response_handle, "REGISTER_FAILED", "Failed to create flutter-pi texture", &STDNULL);
        return;
    }

    struct rune_gl_entry *entry = calloc(1, sizeof(*entry));
    if (entry == NULL) {
        texture_destroy(tex);
        syms.destroy(renderer, NULL);
        if (syms.handle != NULL) {
            dlclose(syms.handle);
        }
        platch_respond_error_std(response_handle, "CREATE_FAILED", "Out of memory", &STDNULL);
        return;
    }

    atomic_init(&entry->refcount, 1);
    pthread_mutex_init(&entry->lock, NULL);
    entry->texture = tex;
    entry->texture_id = texture_get_id(tex);
    entry->syms = syms;
    entry->renderer = renderer;
    entry->width = clamp_dim(w);
    entry->height = clamp_dim(h);
    entry->next = plugin->entries;
    plugin->entries = entry;

    struct std_value result = STDINT64(entry->texture_id);
    platch_respond_success_std(response_handle, &result);
}

static void handle_resize(
    struct rune_gl_plugin *plugin,
    struct std_value *args,
    const FlutterPlatformMessageResponseHandle *response_handle
) {
    int64_t texture_id = -1;
    int64_t w = RUNE_GL_MIN_DIM;
    int64_t h = RUNE_GL_MIN_DIM;
    if (!map_get_int(args, "textureId", &texture_id) ||
        !map_get_int(args, "width", &w) ||
        !map_get_int(args, "height", &h)) {
        platch_respond_error_std(response_handle, "INVALID_ARGS", "resize requires textureId, width, height", &STDNULL);
        return;
    }

    struct rune_gl_entry *entry = find_entry(plugin, texture_id);
    if (entry == NULL) {
        platch_respond_error_std(response_handle, "NOT_FOUND", "Unknown textureId", &STDNULL);
        return;
    }

    pthread_mutex_lock(&entry->lock);
    entry->width = clamp_dim(w);
    entry->height = clamp_dim(h);
    pthread_mutex_unlock(&entry->lock);

    platch_respond_success_std(response_handle, &STDNULL);
}

static void handle_set_scene(
    struct rune_gl_plugin *plugin,
    struct std_value *args,
    const FlutterPlatformMessageResponseHandle *response_handle
) {
    int64_t texture_id = -1;
    const char *scene_id = map_get_string(args, "sceneId");
    if (!map_get_int(args, "textureId", &texture_id) || scene_id == NULL) {
        platch_respond_error_std(response_handle, "INVALID_ARGS", "setScene requires textureId and sceneId", &STDNULL);
        return;
    }

    struct rune_gl_entry *entry = find_entry(plugin, texture_id);
    if (entry == NULL) {
        platch_respond_error_std(response_handle, "NOT_FOUND", "Unknown textureId", &STDNULL);
        return;
    }

    char *dup = strdup(scene_id);
    if (dup == NULL) {
        platch_respond_error_std(response_handle, "SET_SCENE_FAILED", "Out of memory", &STDNULL);
        return;
    }

    pthread_mutex_lock(&entry->lock);
    if (entry->pending_destroy || entry->renderer == NULL) {
        pthread_mutex_unlock(&entry->lock);
        free(dup);
        platch_respond_error_std(response_handle, "SET_SCENE_FAILED", "RuneGlTexture has been disposed", &STDNULL);
        return;
    }
    free(entry->pending_scene_id);
    entry->pending_scene_id = dup;
    pthread_mutex_unlock(&entry->lock);

    platch_respond_success_std(response_handle, &STDNULL);
}

static void handle_mark_frame_available(
    struct rune_gl_plugin *plugin,
    struct std_value *args,
    const FlutterPlatformMessageResponseHandle *response_handle
) {
    int64_t texture_id = -1;
    if (!map_get_int(args, "textureId", &texture_id)) {
        platch_respond_error_std(response_handle, "INVALID_ARGS", "markFrameAvailable requires textureId", &STDNULL);
        return;
    }

    struct rune_gl_entry *entry = find_entry(plugin, texture_id);
    if (entry == NULL || entry->texture == NULL) {
        platch_respond_success_std(response_handle, &STDNULL);
        return;
    }

    struct rune_gl_entry *ref = rune_gl_entry_ref(entry);
    struct unresolved_texture_frame frame = {
        .resolve = on_resolve_texture_frame,
        .destroy = on_unresolved_frame_destroy,
        .userdata = ref,
    };
    if (texture_push_unresolved_frame(entry->texture, &frame) != 0) {
        rune_gl_entry_unref(ref);
    }

    platch_respond_success_std(response_handle, &STDNULL);
}

static void handle_dispose(
    struct rune_gl_plugin *plugin,
    struct std_value *args,
    const FlutterPlatformMessageResponseHandle *response_handle
) {
    int64_t texture_id = -1;
    if (!map_get_int(args, "textureId", &texture_id)) {
        platch_respond_error_std(response_handle, "INVALID_ARGS", "dispose requires textureId", &STDNULL);
        return;
    }

    struct rune_gl_entry *entry = remove_entry(plugin, texture_id);
    if (entry != NULL) {
        pthread_mutex_lock(&entry->lock);
        entry->pending_destroy = true;
        pthread_mutex_unlock(&entry->lock);

        // Request one final raster-thread resolve to release GL resources on
        // Flutter's active GL context, plus a 200ms platform-thread fallback in
        // case the TextureLayer has already unmounted.
        if (entry->texture != NULL) {
            struct rune_gl_entry *frame_ref = rune_gl_entry_ref(entry);
            struct unresolved_texture_frame frame = {
                .resolve = on_resolve_texture_frame,
                .destroy = on_unresolved_frame_destroy,
                .userdata = frame_ref,
            };
            if (texture_push_unresolved_frame(entry->texture, &frame) != 0) {
                rune_gl_entry_unref(frame_ref);
            }
        }

        struct rune_gl_entry *timer_ref = rune_gl_entry_ref(entry);
        uint64_t target_usec = monotonic_now_usec() + RUNE_GL_DISPOSE_FALLBACK_USEC;
        if (flutterpi_post_platform_task_with_time(on_finish_destroy_on_platform, timer_ref, target_usec) != 0) {
            on_finish_destroy_on_platform(timer_ref);
        }
    }

    platch_respond_success_std(response_handle, &STDNULL);
}

static void on_rune_gl_message(void *userdata, const FlutterPlatformMessage *message) {
    struct rune_gl_plugin *plugin = (struct rune_gl_plugin *) userdata;
    if (message->response_handle == NULL) {
        return;
    }

    struct platch_obj object;
    int ok = platch_decode((const uint8_t *) message->message, message->message_size, kStandardMethodCall, &object);
    if (ok != 0 || object.method == NULL) {
        platch_respond_error_std(message->response_handle, "DECODE_ERROR", "Failed to decode method call", &STDNULL);
        return;
    }

    if (strcmp(object.method, "create") == 0) {
        handle_create(plugin, &object.std_arg, message->response_handle);
    } else if (strcmp(object.method, "resize") == 0) {
        handle_resize(plugin, &object.std_arg, message->response_handle);
    } else if (strcmp(object.method, "setScene") == 0) {
        handle_set_scene(plugin, &object.std_arg, message->response_handle);
    } else if (strcmp(object.method, "markFrameAvailable") == 0) {
        handle_mark_frame_available(plugin, &object.std_arg, message->response_handle);
    } else if (strcmp(object.method, "dispose") == 0) {
        handle_dispose(plugin, &object.std_arg, message->response_handle);
    } else {
        platch_respond_not_implemented(message->response_handle);
    }

    platch_free_obj(&object);
}

enum plugin_init_result rune_gl_texture_init(struct flutterpi *flutterpi, void **userdata_out) {
    struct rune_gl_plugin *plugin = calloc(1, sizeof(*plugin));
    if (plugin == NULL) {
        return PLUGIN_INIT_RESULT_ERROR;
    }

    plugin->flutterpi = flutterpi;
    plugin->entries = NULL;

    struct plugin_registry *registry = flutterpi_get_plugin_registry(flutterpi);
    plugin_registry_set_receiver_v2_locked(registry, RUNE_GL_CHANNEL, on_rune_gl_message, plugin);

    *userdata_out = plugin;
    return PLUGIN_INIT_RESULT_INITIALIZED;
}

void rune_gl_texture_deinit(struct flutterpi *flutterpi, void *userdata) {
    struct rune_gl_plugin *plugin = (struct rune_gl_plugin *) userdata;
    struct plugin_registry *registry = flutterpi_get_plugin_registry(flutterpi);
    plugin_registry_remove_receiver_v2_locked(registry, RUNE_GL_CHANNEL);

    if (plugin == NULL) {
        return;
    }

    struct rune_gl_entry *cur = plugin->entries;
    plugin->entries = NULL;
    while (cur != NULL) {
        struct rune_gl_entry *next = cur->next;
        cur->next = NULL;
        if (!cur->texture_destroyed) {
            cur->texture_destroyed = true;
            if (cur->texture != NULL) {
                texture_destroy(cur->texture);
                cur->texture = NULL;
            }
        }
        rune_gl_entry_unref(cur);
        cur = next;
    }

    free(plugin);
}

FLUTTERPI_PLUGIN("rune_gl_texture", rune_gl_texture, rune_gl_texture_init, rune_gl_texture_deinit)

#endif  // HAVE_EGL_GLES2
