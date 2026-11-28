#include "my_application.h"

#include <dlfcn.h>
#include <flutter_linux/flutter_linux.h>
#include <bitsdojo_window_linux/bitsdojo_window_plugin.h>
#ifdef GDK_WINDOWING_X11
#include <gdk/gdkx.h>
#endif
#ifdef GDK_WINDOWING_WAYLAND
#include <gdk/gdkwayland.h>
#endif
#include <string>

#include "flutter/generated_plugin_registrant.h"

// Global reference to the bitsdojo window for dynamic frame control
static GtkWindow* main_window = nullptr;
static void* g_bdw = nullptr;

struct _MyApplication {
  GtkApplication parent_instance;
  char** dart_entrypoint_arguments;

  // Delivers scene files (.runescene) to Dart.
  FlMethodChannel* scene_channel;
  // Reports the GPU used to render Rune.
  FlMethodChannel* gpu_info_channel;
  // Scene file paths received before Dart called takePending.
  GPtrArray* pending_scene_files;
  gboolean dart_listening;
};

G_DEFINE_TYPE(MyApplication, my_application, GTK_TYPE_APPLICATION)

// Simple method channel handler for Linux window frame control
static void method_call_handler(FlMethodChannel* channel, FlMethodCall* method_call,
                                gpointer user_data) {
  const gchar* method = fl_method_call_get_name(method_call);

  if (strcmp(method, "set_custom_frame") == 0) {
    g_print("set_custom_frame method called\n");

    FlValue* args = fl_method_call_get_args(method_call);
    if (fl_value_get_type(args) == FL_VALUE_TYPE_MAP) {
      FlValue* enabled_value = fl_value_lookup_string(args, "enabled");
      if (enabled_value != nullptr) {
        bool enabled = fl_value_get_bool(enabled_value);
        g_print("Custom frame setting: %s\n", enabled ? "enabled" : "disabled");

        // Actually implement the frame control
        if (main_window != nullptr) {
          if (enabled) {
            // Enable custom frame: remove GTK decorations for frameless window
            gtk_window_set_decorated(main_window, FALSE);
            g_print("GTK window decorations removed (frameless mode)\n");
          } else {
            // Disable custom frame: restore GTK decorations
            gtk_window_set_decorated(main_window, TRUE);
            g_print("GTK window decorations restored (framed mode)\n");
          }
        } else {
          g_print("Error: main_window is null\n");
        }
      }
    }

    // Return success response
    g_autoptr(FlValue) result = fl_value_new_bool(true);
    fl_method_call_respond(method_call, FL_METHOD_RESPONSE(fl_method_success_response_new(result)), nullptr);
  } else {
    fl_method_call_respond_not_implemented(method_call, nullptr);
  }
}

// Probes the GPU renderer name on Flutter's EGL/GLES display.
static std::string probe_linux_renderer_gpu() {
  static std::string cached_gpu;
  if (!cached_gpu.empty()) {
    return cached_gpu;
  }

  const char* renderer_env = g_getenv("FLUTTER_LINUX_RENDERER");
  if (g_strcmp0(renderer_env, "software") == 0) {
    cached_gpu = "Software";
    return cached_gpu;
  }

  void* egl_lib = dlopen("libEGL.so.1", RTLD_NOW | RTLD_NOLOAD);
  if (egl_lib == nullptr) {
    egl_lib = dlopen("libEGL.so.1", RTLD_NOW);
  }
  if (egl_lib == nullptr) {
    return "";
  }

  using EGLDisplay = void*;
  using EGLContext = void*;
  using EGLSurface = void*;
  using EGLConfig = void*;
  using EGLint = int32_t;
  using EGLBoolean = unsigned int;
  using EGLenum = unsigned int;

  constexpr EGLBoolean kEglTrue = 1;
  constexpr EGLint kEglNone = 0x3038;
  constexpr EGLint kEglDraw = 0x3059;
  constexpr EGLint kEglRead = 0x305A;
  constexpr EGLint kEglRenderableType = 0x3040;
  constexpr EGLint kEglOpenglEs2Bit = 0x0004;
  constexpr EGLint kEglContextClientVersion = 0x3098;
  constexpr EGLenum kEglOpenglEsApi = 0x30A0;
  constexpr EGLenum kEglPlatformX11Ext = 0x31D5;
  constexpr EGLenum kEglPlatformWaylandExt = 0x31D8;
  constexpr unsigned int kGlRenderer = 0x1F01;

  auto egl_get_proc_address =
      reinterpret_cast<void* (*)(const char*)>(dlsym(egl_lib, "eglGetProcAddress"));
  auto egl_initialize = reinterpret_cast<EGLBoolean (*)(EGLDisplay, EGLint*, EGLint*)>(
      dlsym(egl_lib, "eglInitialize"));
  auto egl_query_api = reinterpret_cast<EGLenum (*)()>(dlsym(egl_lib, "eglQueryAPI"));
  auto egl_bind_api = reinterpret_cast<EGLBoolean (*)(EGLenum)>(dlsym(egl_lib, "eglBindAPI"));
  auto egl_get_current_display =
      reinterpret_cast<EGLDisplay (*)()>(dlsym(egl_lib, "eglGetCurrentDisplay"));
  auto egl_get_current_context =
      reinterpret_cast<EGLContext (*)()>(dlsym(egl_lib, "eglGetCurrentContext"));
  auto egl_get_current_surface =
      reinterpret_cast<EGLSurface (*)(EGLint)>(dlsym(egl_lib, "eglGetCurrentSurface"));
  auto egl_choose_config = reinterpret_cast<EGLBoolean (*)(
      EGLDisplay, const EGLint*, EGLConfig*, EGLint, EGLint*)>(dlsym(egl_lib, "eglChooseConfig"));
  auto egl_create_context = reinterpret_cast<EGLContext (*)(
      EGLDisplay, EGLConfig, EGLContext, const EGLint*)>(dlsym(egl_lib, "eglCreateContext"));
  auto egl_make_current = reinterpret_cast<EGLBoolean (*)(
      EGLDisplay, EGLSurface, EGLSurface, EGLContext)>(dlsym(egl_lib, "eglMakeCurrent"));
  auto egl_destroy_context =
      reinterpret_cast<EGLBoolean (*)(EGLDisplay, EGLContext)>(dlsym(egl_lib, "eglDestroyContext"));

  if (!egl_get_proc_address || !egl_initialize || !egl_query_api || !egl_bind_api ||
      !egl_get_current_display || !egl_get_current_context || !egl_get_current_surface ||
      !egl_choose_config || !egl_create_context || !egl_make_current || !egl_destroy_context) {
    return "";
  }

  auto egl_get_platform_display_ext =
      reinterpret_cast<EGLDisplay (*)(EGLenum, void*, const EGLint*)>(
          egl_get_proc_address("eglGetPlatformDisplayEXT"));

  EGLDisplay display = nullptr;
  GdkDisplay* gdk_display = gdk_display_get_default();
  if (gdk_display != nullptr && egl_get_platform_display_ext != nullptr) {
#ifdef GDK_WINDOWING_WAYLAND
    if (GDK_IS_WAYLAND_DISPLAY(gdk_display)) {
      display = egl_get_platform_display_ext(
          kEglPlatformWaylandExt, gdk_wayland_display_get_wl_display(gdk_display), nullptr);
    }
#endif
#ifdef GDK_WINDOWING_X11
    if (display == nullptr && GDK_IS_X11_DISPLAY(gdk_display)) {
      display = egl_get_platform_display_ext(
          kEglPlatformX11Ext, gdk_x11_display_get_xdisplay(gdk_display), nullptr);
    }
#endif
  }

  if (display == nullptr || egl_initialize(display, nullptr, nullptr) != kEglTrue) {
    return "";
  }

  auto gl_get_string =
      reinterpret_cast<const unsigned char* (*)(unsigned int)>(egl_get_proc_address("glGetString"));
  if (gl_get_string == nullptr) {
    void* gles_lib = dlopen("libGLESv2.so.2", RTLD_NOW | RTLD_NOLOAD);
    if (gles_lib == nullptr) {
      gles_lib = dlopen("libGLESv2.so.2", RTLD_NOW);
    }
    if (gles_lib != nullptr) {
      gl_get_string =
          reinterpret_cast<const unsigned char* (*)(unsigned int)>(dlsym(gles_lib, "glGetString"));
    }
  }
  if (gl_get_string == nullptr) {
    return "";
  }

  const EGLenum previous_api = egl_query_api();
  const EGLDisplay previous_display = egl_get_current_display();
  const EGLContext previous_context = egl_get_current_context();
  const EGLSurface previous_draw = egl_get_current_surface(kEglDraw);
  const EGLSurface previous_read = egl_get_current_surface(kEglRead);

  egl_bind_api(kEglOpenglEsApi);
  const EGLint config_attrs[] = {kEglRenderableType, kEglOpenglEs2Bit, kEglNone};
  const EGLint context_attrs[] = {kEglContextClientVersion, 2, kEglNone};
  EGLConfig config = nullptr;
  EGLint num_configs = 0;
  EGLContext context = nullptr;
  if (egl_choose_config(display, config_attrs, &config, 1, &num_configs) == kEglTrue &&
      num_configs > 0) {
    context = egl_create_context(display, config, nullptr, context_attrs);
  }

  if (context != nullptr && egl_make_current(display, nullptr, nullptr, context) == kEglTrue) {
    const unsigned char* renderer = gl_get_string(kGlRenderer);
    if (renderer != nullptr) {
      cached_gpu = reinterpret_cast<const char*>(renderer);
    }
    egl_make_current(display, nullptr, nullptr, nullptr);
  }

  if (context != nullptr) {
    egl_destroy_context(display, context);
  }

  egl_bind_api(previous_api);
  if (previous_context != nullptr) {
    egl_make_current(previous_display, previous_draw, previous_read, previous_context);
  }

  return cached_gpu;
}

static void gpu_info_method_call_handler(FlMethodChannel* channel,
                                         FlMethodCall* method_call,
                                         gpointer user_data) {
  if (strcmp(fl_method_call_get_name(method_call), "getRendererGpu") == 0) {
    std::string gpu = probe_linux_renderer_gpu();
    g_autoptr(FlValue) result =
        gpu.empty() ? fl_value_new_null() : fl_value_new_string(gpu.c_str());
    g_autoptr(FlMethodResponse) response =
        FL_METHOD_RESPONSE(fl_method_success_response_new(result));
    fl_method_call_respond(method_call, response, nullptr);
  } else {
    fl_method_call_respond_not_implemented(method_call, nullptr);
  }
}

// Scene files: paths queue until Dart has called takePending once, then they
// are sent with "open".
static void scene_method_call_handler(FlMethodChannel* channel,
                                      FlMethodCall* method_call,
                                      gpointer user_data) {
  MyApplication* self = MY_APPLICATION(user_data);
  if (strcmp(fl_method_call_get_name(method_call), "takePending") == 0) {
    g_autoptr(FlValue) paths = fl_value_new_list();
    for (guint i = 0; i < self->pending_scene_files->len; i++) {
      fl_value_append_take(
          paths, fl_value_new_string(
                     static_cast<const gchar*>(self->pending_scene_files->pdata[i])));
    }
    g_ptr_array_set_size(self->pending_scene_files, 0);
    self->dart_listening = TRUE;
    g_autoptr(FlMethodResponse) response =
        FL_METHOD_RESPONSE(fl_method_success_response_new(paths));
    fl_method_call_respond(method_call, response, nullptr);
  } else {
    fl_method_call_respond_not_implemented(method_call, nullptr);
  }
}

// Queues the path, or sends it to Dart once Dart is listening.
static void receive_scene_file(MyApplication* self, const gchar* path) {
  if (self->dart_listening && self->scene_channel != nullptr) {
    g_autoptr(FlValue) paths = fl_value_new_list();
    fl_value_append_take(paths, fl_value_new_string(path));
    fl_method_channel_invoke_method(self->scene_channel, "open", paths, nullptr,
                                    nullptr, nullptr);
  } else {
    g_ptr_array_add(self->pending_scene_files, g_strdup(path));
  }
}

// Implements GApplication::activate.
static void my_application_activate(GApplication* application) {
  MyApplication* self = MY_APPLICATION(application);

  // A second launch activates this instance: show the window it already has.
  if (main_window != nullptr) {
    gtk_window_present(main_window);
    return;
  }

  GtkWindow* window =
      GTK_WINDOW(gtk_application_window_new(GTK_APPLICATION(application)));

  // Enforce client side decorations iff. GTK_CSD is present and equal to 1
  if (g_strcmp0(g_getenv("GTK_CSD"), "1") == 0) {
    GtkHeaderBar* header_bar = GTK_HEADER_BAR(gtk_header_bar_new());
    gtk_widget_show(GTK_WIDGET(header_bar));
    gtk_header_bar_set_title(header_bar, "rune");
    gtk_header_bar_set_show_close_button(header_bar, TRUE);
    gtk_window_set_titlebar(window, GTK_WIDGET(header_bar));
  } else {
    gtk_window_set_title(window, "rune");
  }

  // Initialize bitsdojo window and set initial frame
  g_bdw = bitsdojo_window_from(window);
  // Note: We can't easily cast this to the correct type, so we'll handle it differently
  // For now, we initialize with the default frame setting

  gtk_window_set_default_size(window, 0, 0);
  gtk_widget_show(GTK_WIDGET(window));

  g_autoptr(FlDartProject) project = fl_dart_project_new();
  // Use Skia to avoid large transient render-target retirement during popups.
  fl_dart_project_set_enable_impeller(project, FALSE);
  fl_dart_project_set_dart_entrypoint_arguments(project, self->dart_entrypoint_arguments);

  FlView* view = fl_view_new(project);
  gtk_widget_show(GTK_WIDGET(view));
  gtk_container_add(GTK_CONTAINER(window), GTK_WIDGET(view));

  // Store references for method channel access
  main_window = window;

  fl_register_plugins(FL_PLUGIN_REGISTRY(view));

  // The Rust hub registers the visualizer's texture with the engine itself. Its
  // symbols are looked up at run time: the Dart side (rinf) loads libhub.so as
  // well, and a missing library or symbol only leaves the visualizer without a
  // texture.
  void* hub = dlopen("libhub.so", RTLD_NOW | RTLD_NOLOAD);
  if (hub == nullptr) {
    hub = dlopen("libhub.so", RTLD_NOW);
  }
  if (hub != nullptr) {
    if (auto attach = reinterpret_cast<bool (*)(void*)>(
            dlsym(hub, "rune_flutter_attach"))) {
      attach(fl_view_get_engine(view));
    }
  }

  // Initialize bitsdojo window
  g_bdw = bitsdojo_window_from(window);

  // Set up simple method channel for Linux window frame control
  g_autoptr(FlMethodChannel) channel = fl_method_channel_new(
      fl_engine_get_binary_messenger(fl_view_get_engine(view)),
      "not.ci.rune/linux_window_frame",
      FL_METHOD_CODEC(fl_standard_method_codec_new()));

  fl_method_channel_set_method_call_handler(channel, method_call_handler, nullptr, nullptr);

  self->scene_channel = fl_method_channel_new(
      fl_engine_get_binary_messenger(fl_view_get_engine(view)),
      "ci.not.rune/scene_files",
      FL_METHOD_CODEC(fl_standard_method_codec_new()));
  fl_method_channel_set_method_call_handler(self->scene_channel,
                                            scene_method_call_handler, self,
                                            nullptr);

  self->gpu_info_channel = fl_method_channel_new(
      fl_engine_get_binary_messenger(fl_view_get_engine(view)),
      "ci.not.rune/gpu_info",
      FL_METHOD_CODEC(fl_standard_method_codec_new()));
  fl_method_channel_set_method_call_handler(self->gpu_info_channel,
                                            gpu_info_method_call_handler, self,
                                            nullptr);

  gtk_widget_grab_focus(GTK_WIDGET(view));
}

// Implements GApplication::open. A second launch forwards its scene files to
// this instance, which is the only one with a window.
static void my_application_open(GApplication* application, GFile** files,
                                gint n_files, const gchar* hint) {
  MyApplication* self = MY_APPLICATION(application);
  for (gint i = 0; i < n_files; i++) {
    g_autofree gchar* path = g_file_get_path(files[i]);
    if (path != nullptr) {
      receive_scene_file(self, path);
    }
  }
  if (main_window != nullptr) {
    gtk_window_present(main_window);
  }
}

// Implements GApplication::local_command_line.
static gboolean my_application_local_command_line(GApplication* application, gchar*** arguments, int* exit_status) {
  MyApplication* self = MY_APPLICATION(application);
  // Strip out the first argument as it is the binary name.
  self->dart_entrypoint_arguments = g_strdupv(*arguments + 1);

  g_autoptr(GError) error = nullptr;
  if (!g_application_register(application, nullptr, &error)) {
     g_warning("Failed to register: %s", error->message);
     *exit_status = 1;
     return TRUE;
  }

  if (g_application_get_is_remote(application)) {
    // Another instance is running. Hand it the scene files, or just ask it to
    // show its window, and let this process exit.
    g_autoptr(GPtrArray) files = g_ptr_array_new_with_free_func(g_object_unref);
    for (gchar** argument = self->dart_entrypoint_arguments;
         *argument != nullptr; argument++) {
      g_autofree gchar* lower = g_ascii_strdown(*argument, -1);
      if (g_str_has_suffix(lower, ".runescene")) {
        g_ptr_array_add(files, g_file_new_for_commandline_arg(*argument));
      }
    }
    if (files->len > 0) {
      g_application_open(application, reinterpret_cast<GFile**>(files->pdata),
                         files->len, "");
    } else {
      g_application_activate(application);
    }
    *exit_status = 0;
    return TRUE;
  }

  g_application_activate(application);
  *exit_status = 0;

  return TRUE;
}

// Implements GApplication::startup.
static void my_application_startup(GApplication* application) {
  //MyApplication* self = MY_APPLICATION(object);

  // Perform any actions required at application startup.

  G_APPLICATION_CLASS(my_application_parent_class)->startup(application);
}

// Implements GApplication::shutdown.
static void my_application_shutdown(GApplication* application) {
  //MyApplication* self = MY_APPLICATION(object);

  // Perform any actions required at application shutdown.

  G_APPLICATION_CLASS(my_application_parent_class)->shutdown(application);
}

// Implements GObject::dispose.
static void my_application_dispose(GObject* object) {
  MyApplication* self = MY_APPLICATION(object);
  g_clear_pointer(&self->dart_entrypoint_arguments, g_strfreev);
  g_clear_object(&self->scene_channel);
  g_clear_object(&self->gpu_info_channel);
  g_clear_pointer(&self->pending_scene_files, g_ptr_array_unref);
  G_OBJECT_CLASS(my_application_parent_class)->dispose(object);
}

static void my_application_class_init(MyApplicationClass* klass) {
  G_APPLICATION_CLASS(klass)->activate = my_application_activate;
  G_APPLICATION_CLASS(klass)->open = my_application_open;
  G_APPLICATION_CLASS(klass)->local_command_line = my_application_local_command_line;
  G_APPLICATION_CLASS(klass)->startup = my_application_startup;
  G_APPLICATION_CLASS(klass)->shutdown = my_application_shutdown;
  G_OBJECT_CLASS(klass)->dispose = my_application_dispose;
}

static void my_application_init(MyApplication* self) {
  self->pending_scene_files = g_ptr_array_new_with_free_func(g_free);
}

MyApplication* my_application_new() {
  const gchar* flatpak_application_id = g_getenv("FLATPAK_ID");

  return MY_APPLICATION(g_object_new(
      my_application_get_type(), "application-id",
      g_strcmp0(flatpak_application_id, "") > 0 ? flatpak_application_id
                                                : APPLICATION_ID,
      "flags", G_APPLICATION_HANDLES_OPEN, nullptr));
}
