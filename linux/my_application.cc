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
#include <vector>

#include "flutter/generated_plugin_registrant.h"
#include "assistant_layer_shell.h"

// Global reference to the bitsdojo window for dynamic frame control
static GtkWindow* main_window = nullptr;
static void* g_bdw = nullptr;

struct _MyApplication {
  GtkApplication parent_instance;
  char** dart_entrypoint_arguments;

  // Reports the GPU used to render Rune.
  FlMethodChannel* gpu_info_channel;

  // Places the assistant window as a compositor overlay.
  FlMethodChannel* layer_shell_channel;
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

// Places the assistant window as a compositor overlay instead of a toplevel.
static void layer_shell_method_call_handler(FlMethodChannel* channel,
                                            FlMethodCall* method_call,
                                            gpointer user_data) {
  const gchar* method = fl_method_call_get_name(method_call);
  FlValue* args = fl_method_call_get_args(method_call);
  if (fl_value_get_type(args) != FL_VALUE_TYPE_MAP) {
    fl_method_call_respond_not_implemented(method_call, nullptr);
    return;
  }
  // Display geometry is read here on the GTK main thread; the Dart UI isolate
  // must never call GDK itself, or it races the platform thread's wl_display.
  if (strcmp(method, "display_info") == 0) {
    const std::vector<double> info = rune_display_info();
    g_autoptr(FlValue) result = fl_value_new_list();
    for (const double value : info) {
      fl_value_append_take(result, fl_value_new_float(value));
    }
    fl_method_call_respond(
        method_call, FL_METHOD_RESPONSE(fl_method_success_response_new(result)),
        nullptr);
    return;
  }
  FlValue* handle = fl_value_lookup_string(args, "handle");
  if (handle == nullptr || fl_value_get_type(handle) != FL_VALUE_TYPE_INT) {
    fl_method_call_respond_error(method_call, "bad_handle",
                                 "Expected a window handle", nullptr, nullptr);
    return;
  }
  auto* window = GTK_WINDOW(fl_value_get_int(handle));
  if (strcmp(method, "window_show") == 0) {
    rune_window_show(window);
    g_autoptr(FlValue) result = fl_value_new_bool(true);
    fl_method_call_respond(
        method_call, FL_METHOD_RESPONSE(fl_method_success_response_new(result)),
        nullptr);
  } else if (strcmp(method, "window_move") == 0) {
    rune_window_move(window, fl_value_get_float(fl_value_lookup_string(args, "x")),
                     fl_value_get_float(fl_value_lookup_string(args, "y")));
    g_autoptr(FlValue) result = fl_value_new_bool(true);
    fl_method_call_respond(
        method_call, FL_METHOD_RESPONSE(fl_method_success_response_new(result)),
        nullptr);
  } else if (strcmp(method, "attach") == 0) {
    g_autoptr(FlValue) result =
        fl_value_new_bool(rune_layer_shell_attach(window));
    fl_method_call_respond(
        method_call, FL_METHOD_RESPONSE(fl_method_success_response_new(result)),
        nullptr);
  } else if (strcmp(method, "set_rect") == 0) {
    rune_layer_shell_set_rect(window, fl_value_get_float(fl_value_lookup_string(args, "x")),
                              fl_value_get_float(fl_value_lookup_string(args, "y")),
                              fl_value_get_float(fl_value_lookup_string(args, "width")),
                              fl_value_get_float(fl_value_lookup_string(args, "height")));
    g_autoptr(FlValue) result = fl_value_new_bool(true);
    fl_method_call_respond(
        method_call, FL_METHOD_RESPONSE(fl_method_success_response_new(result)),
        nullptr);
  } else if (strcmp(method, "set_input") == 0) {
    FlValue* rects = fl_value_lookup_string(args, "rects");
    std::vector<double> flat;
    if (rects != nullptr && fl_value_get_type(rects) == FL_VALUE_TYPE_LIST) {
      const size_t n = fl_value_get_length(rects);
      flat.reserve(n);
      for (size_t i = 0; i < n; i++) {
        flat.push_back(fl_value_get_float(fl_value_get_list_value(rects, i)));
      }
    }
    rune_layer_shell_set_input(window, flat.data(), flat.size() / 4);
    g_autoptr(FlValue) result = fl_value_new_bool(true);
    fl_method_call_respond(
        method_call, FL_METHOD_RESPONSE(fl_method_success_response_new(result)),
        nullptr);
  } else if (strcmp(method, "detach") == 0) {
    rune_layer_shell_detach(window);
    g_autoptr(FlValue) result = fl_value_new_bool(true);
    fl_method_call_respond(
        method_call, FL_METHOD_RESPONSE(fl_method_success_response_new(result)),
        nullptr);
  } else {
    fl_method_call_respond_not_implemented(method_call, nullptr);
  }
}

// Reports Wayland off-screen/occluded transitions for the main window back to
// Dart so main-window animations can pause while the desktop assistant runs.
static void on_main_window_visibility_changed(gboolean visible,
                                              gpointer user_data) {
  auto* self = MY_APPLICATION(user_data);
  if (self == nullptr || self->layer_shell_channel == nullptr) {
    return;
  }
  g_autoptr(FlValue) args = fl_value_new_map();
  fl_value_set_string_take(args, "visible", fl_value_new_bool(visible));
  fl_method_channel_invoke_method(self->layer_shell_channel,
                                  "main_window_visibility", args, nullptr,
                                  nullptr, nullptr);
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

  // Initialize bitsdojo window
  g_bdw = bitsdojo_window_from(window);

  // Set up simple method channel for Linux window frame control
  g_autoptr(FlMethodChannel) channel = fl_method_channel_new(
      fl_engine_get_binary_messenger(fl_view_get_engine(view)),
      "not.ci.rune/linux_window_frame",
      FL_METHOD_CODEC(fl_standard_method_codec_new()));

  fl_method_channel_set_method_call_handler(channel, method_call_handler, nullptr, nullptr);

  self->gpu_info_channel = fl_method_channel_new(
      fl_engine_get_binary_messenger(fl_view_get_engine(view)),
      "ci.not.rune/gpu_info",
      FL_METHOD_CODEC(fl_standard_method_codec_new()));
  fl_method_channel_set_method_call_handler(self->gpu_info_channel,
                                            gpu_info_method_call_handler, self,
                                            nullptr);

  self->layer_shell_channel = fl_method_channel_new(
      fl_engine_get_binary_messenger(fl_view_get_engine(view)),
      "ci.not.rune/assistant_layer_shell",
      FL_METHOD_CODEC(fl_standard_method_codec_new()));
  fl_method_channel_set_method_call_handler(self->layer_shell_channel,
                                            layer_shell_method_call_handler,
                                            self, nullptr);

  rune_main_window_watch_visibility(window, on_main_window_visibility_changed,
                                    self);

  gtk_widget_grab_focus(GTK_WIDGET(view));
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
    // Another instance is running; ask it to show its window and exit.
    g_application_activate(application);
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
  g_clear_object(&self->gpu_info_channel);
  g_clear_object(&self->layer_shell_channel);
  G_OBJECT_CLASS(my_application_parent_class)->dispose(object);
}

static void my_application_class_init(MyApplicationClass* klass) {
  G_APPLICATION_CLASS(klass)->activate = my_application_activate;
  G_APPLICATION_CLASS(klass)->local_command_line = my_application_local_command_line;
  G_APPLICATION_CLASS(klass)->startup = my_application_startup;
  G_APPLICATION_CLASS(klass)->shutdown = my_application_shutdown;
  G_OBJECT_CLASS(klass)->dispose = my_application_dispose;
}

static void my_application_init(MyApplication* self) {}

MyApplication* my_application_new() {
  const gchar* flatpak_application_id = g_getenv("FLATPAK_ID");

  return MY_APPLICATION(g_object_new(
      my_application_get_type(), "application-id",
      g_strcmp0(flatpak_application_id, "") > 0 ? flatpak_application_id
                                                : APPLICATION_ID,
      nullptr));
}
