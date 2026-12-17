#ifndef RUNE_GL_TEXTURE_H_
#define RUNE_GL_TEXTURE_H_

#include <flutter_linux/flutter_linux.h>
#include <stdint.h>

G_BEGIN_DECLS

G_DECLARE_FINAL_TYPE(RuneGlTexture,
                     rune_gl_texture,
                     RUNE,
                     GL_TEXTURE,
                     FlTextureGL)

typedef void (*RuneGlTextureDestroyCallback)(RuneGlTexture* texture,
                                             gpointer user_data);

RuneGlTexture* rune_gl_texture_new(uint32_t width,
                                   uint32_t height,
                                   const char* shader_dir,
                                   const char* asset_dir,
                                   const char* cache_dir,
                                   const char* scene_id,
                                   GError** error);

void rune_gl_texture_resize(RuneGlTexture* self,
                            uint32_t width,
                            uint32_t height);

gboolean rune_gl_texture_set_scene(RuneGlTexture* self,
                                   const char* scene_id,
                                   GError** error);

typedef struct _RuneGlWarmupProgress {
  uint32_t completed_steps;
  uint32_t total_steps;
  float progress;
  float eta_seconds;
  int32_t current_scene_id;
  uint8_t is_complete;
} RuneGlWarmupProgress;

gboolean rune_gl_texture_start_warmup(RuneGlTexture* self,
                                      uint32_t tier,
                                      RuneGlWarmupProgress* out_progress,
                                      gboolean* out_active,
                                      GError** error);

gboolean rune_gl_texture_get_warmup_progress(
    RuneGlTexture* self,
    RuneGlWarmupProgress* out_progress,
    gboolean* out_active);

gboolean rune_gl_texture_request_destroy(
    RuneGlTexture* self,
    RuneGlTextureDestroyCallback on_destroyed,
    gpointer user_data,
    GDestroyNotify destroy_notify);

G_END_DECLS

#endif  // RUNE_GL_TEXTURE_H_
