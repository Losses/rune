#include "my_application.h"

#include <dirent.h>
#include <dlfcn.h>
#include <flutter_linux/flutter_linux.h>
#include <bitsdojo_window_linux/bitsdojo_window_plugin.h>
#ifdef GDK_WINDOWING_X11
#include <gdk/gdkx.h>
#endif
#ifdef GDK_WINDOWING_WAYLAND
#include <gdk/gdkwayland.h>
#endif
#include <algorithm>
#include <cctype>
#include <cstdint>
#include <cstdlib>
#include <fstream>
#include <optional>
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

  // Whether this process is the isolated desktop assistant.
  gboolean assistant_mode;

  // The assistant overlay window and its runner channel.
  GtkWindow* assistant_window;
  FlMethodChannel* assistant_window_channel;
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

struct LinuxRendererGpuInfo {
  std::string name;
  std::optional<uint32_t> vendor_id;
  std::optional<uint32_t> device_id;
  std::optional<uint32_t> revision;
};

static std::optional<uint32_t> read_sysfs_hex_u32(const std::string& path) {
  std::ifstream file(path);
  if (!file.is_open()) {
    return std::nullopt;
  }
  std::string line;
  if (!std::getline(file, line)) {
    return std::nullopt;
  }
  char* end = nullptr;
  unsigned long value = std::strtoul(line.c_str(), &end, 0);
  if (end == line.c_str()) {
    return std::nullopt;
  }
  return static_cast<uint32_t>(value);
}

static bool is_linux_software_renderer_name(const std::string& name) {
  std::string lower = name;
  std::transform(lower.begin(), lower.end(), lower.begin(),
                 [](unsigned char c) { return static_cast<char>(std::tolower(c)); });
  return lower.find("llvmpipe") != std::string::npos ||
         lower.find("softpipe") != std::string::npos ||
         lower.find("lavapipe") != std::string::npos ||
         lower.find("swiftshader") != std::string::npos ||
         lower.find("virgl") != std::string::npos ||
         lower.find("zink") != std::string::npos;
}

static std::optional<uint32_t> infer_pci_vendor_from_renderer(const std::string& name) {
  std::string lower = name;
  std::transform(lower.begin(), lower.end(), lower.begin(),
                 [](unsigned char c) { return static_cast<char>(std::tolower(c)); });
  if (lower.find("nvidia") != std::string::npos ||
      lower.find("geforce") != std::string::npos ||
      lower.find("quadro") != std::string::npos ||
      lower.find("rtx") != std::string::npos ||
      lower.find("gtx") != std::string::npos) {
    return 0x10de;
  }
  if (lower.find("amd") != std::string::npos ||
      lower.find("radeon") != std::string::npos ||
      lower.find("ati") != std::string::npos) {
    return 0x1002;
  }
  if (lower.find("intel") != std::string::npos ||
      lower.find("iris") != std::string::npos ||
      lower.find("uhd") != std::string::npos) {
    return 0x8086;
  }
  return std::nullopt;
}

static bool is_drm_card_entry(const char* name) {
  if (name == nullptr || strncmp(name, "card", 4) != 0 || name[4] == '\0') {
    return false;
  }
  for (const char* p = name + 4; *p != '\0'; ++p) {
    if (!std::isdigit(static_cast<unsigned char>(*p))) {
      return false;
    }
  }
  return true;
}

static LinuxRendererGpuInfo probe_linux_renderer_gpu_info() {
  static bool probed = false;
  static LinuxRendererGpuInfo cached;
  if (probed) {
    return cached;
  }
  probed = true;

  cached.name = probe_linux_renderer_gpu();
  if (is_linux_software_renderer_name(cached.name)) {
    return cached;
  }

  struct DrmCandidate {
    uint32_t vendor_id;
    uint32_t device_id;
    std::optional<uint32_t> revision;
    bool boot_vga;
  };
  std::vector<DrmCandidate> candidates;

  DIR* dir = opendir("/sys/class/drm");
  if (dir != nullptr) {
    while (struct dirent* entry = readdir(dir)) {
      if (!is_drm_card_entry(entry->d_name)) {
        continue;
      }
      const std::string dev_dir = std::string("/sys/class/drm/") + entry->d_name + "/device/";
      auto vendor = read_sysfs_hex_u32(dev_dir + "vendor");
      auto device = read_sysfs_hex_u32(dev_dir + "device");
      if (!vendor.has_value() || !device.has_value()) {
        continue;
      }
      auto revision = read_sysfs_hex_u32(dev_dir + "revision");
      auto boot_vga = read_sysfs_hex_u32(dev_dir + "boot_vga");
      candidates.push_back(DrmCandidate{
          *vendor,
          *device,
          revision,
          boot_vga.value_or(0) != 0,
      });
    }
    closedir(dir);
  }

  if (candidates.empty()) {
    return cached;
  }

  const auto expected_vendor = infer_pci_vendor_from_renderer(cached.name);
  const DrmCandidate* selected = nullptr;
  if (expected_vendor.has_value()) {
    for (const auto& c : candidates) {
      if (c.vendor_id == *expected_vendor && c.boot_vga) {
        selected = &c;
        break;
      }
    }
    if (selected == nullptr) {
      for (const auto& c : candidates) {
        if (c.vendor_id == *expected_vendor) {
          selected = &c;
          break;
        }
      }
    }
  } else {
    for (const auto& c : candidates) {
      if (c.boot_vga) {
        selected = &c;
        break;
      }
    }
    if (selected == nullptr && candidates.size() == 1) {
      selected = &candidates[0];
    }
  }

  if (selected != nullptr) {
    cached.vendor_id = selected->vendor_id;
    cached.device_id = selected->device_id;
    cached.revision = selected->revision;
  }
  return cached;
}

static void gpu_info_method_call_handler(FlMethodChannel* channel,
                                         FlMethodCall* method_call,
                                         gpointer user_data) {
  const gchar* method = fl_method_call_get_name(method_call);
  if (strcmp(method, "getRendererGpu") == 0) {
    std::string gpu = probe_linux_renderer_gpu();
    g_autoptr(FlValue) result =
        gpu.empty() ? fl_value_new_null() : fl_value_new_string(gpu.c_str());
    g_autoptr(FlMethodResponse) response =
        FL_METHOD_RESPONSE(fl_method_success_response_new(result));
    fl_method_call_respond(method_call, response, nullptr);
  } else if (strcmp(method, "getRendererGpuInfo") == 0) {
    LinuxRendererGpuInfo info = probe_linux_renderer_gpu_info();
    g_autoptr(FlValue) result = nullptr;
    if (info.name.empty() && !info.vendor_id.has_value() && !info.device_id.has_value()) {
      result = fl_value_new_null();
    } else {
      result = fl_value_new_map();
      fl_value_set_string_take(
          result, "name",
          info.name.empty() ? fl_value_new_null() : fl_value_new_string(info.name.c_str()));
      fl_value_set_string_take(
          result, "vendorId",
          info.vendor_id.has_value() ? fl_value_new_int(static_cast<int64_t>(*info.vendor_id))
                                     : fl_value_new_null());
      fl_value_set_string_take(
          result, "deviceId",
          info.device_id.has_value() ? fl_value_new_int(static_cast<int64_t>(*info.device_id))
                                     : fl_value_new_null());
      fl_value_set_string_take(
          result, "revision",
          info.revision.has_value() ? fl_value_new_int(static_cast<int64_t>(*info.revision))
                                    : fl_value_new_null());
    }
    g_autoptr(FlMethodResponse) response =
        FL_METHOD_RESPONSE(fl_method_success_response_new(result));
    fl_method_call_respond(method_call, response, nullptr);
  } else {
    fl_method_call_respond_not_implemented(method_call, nullptr);
  }
}

// Sends a runner event to the assistant child's Dart side.
static void assistant_send_event(MyApplication* self, const char* name) {
  if (self->assistant_window_channel == nullptr) {
    return;
  }
  g_autoptr(FlValue) args = fl_value_new_null();
  fl_method_channel_invoke_method(self->assistant_window_channel, name, args,
                                  nullptr, nullptr, nullptr);
}

static void on_assistant_surface_closed(gpointer user_data) {
  assistant_send_event(MY_APPLICATION(user_data), "window_close_requested");
}

static gboolean on_assistant_delete_event(GtkWidget* widget, GdkEvent* event,
                                          gpointer user_data) {
  (void)widget;
  (void)event;
  // Dart plays the exit envelope and leaves; keep the window until then.
  assistant_send_event(MY_APPLICATION(user_data), "window_close_requested");
  return TRUE;
}

static void on_assistant_monitors_changed(GdkDisplay* display,
                                          GdkMonitor* monitor,
                                          gpointer user_data) {
  (void)display;
  (void)monitor;
  assistant_send_event(MY_APPLICATION(user_data), "displays_changed");
}

static void on_assistant_scale_changed(GObject* object, GParamSpec* pspec,
                                       gpointer user_data) {
  (void)object;
  (void)pspec;
  assistant_send_event(MY_APPLICATION(user_data), "scale_changed");
}

// The assistant child's runner channel: monitor geometry, placement, the
// click-through input region, show and detach. All rects are logical pixels.
static void assistant_window_method_call_handler(FlMethodChannel* channel,
                                                 FlMethodCall* method_call,
                                                 gpointer user_data) {
  auto* self = MY_APPLICATION(user_data);
  GtkWindow* window = self->assistant_window;
  const gchar* method = fl_method_call_get_name(method_call);
  FlValue* args = fl_method_call_get_args(method_call);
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
  if (strcmp(method, "set_rect") == 0) {
    if (window != nullptr && fl_value_get_type(args) == FL_VALUE_TYPE_LIST &&
        fl_value_get_length(args) >= 4) {
      const double x = fl_value_get_float(fl_value_get_list_value(args, 0));
      const double y = fl_value_get_float(fl_value_get_list_value(args, 1));
      const double width = fl_value_get_float(fl_value_get_list_value(args, 2));
      const double height = fl_value_get_float(fl_value_get_list_value(args, 3));
      if (rune_layer_shell_attached(window)) {
        rune_layer_shell_set_rect(window, x, y, width, height);
      } else {
        // No layer-shell (X11, GNOME): an ordinary toplevel move and resize.
        rune_window_move(window, x, y);
        gtk_window_resize(window, static_cast<gint>(width),
                          static_cast<gint>(height));
      }
    }
    g_autoptr(FlValue) result = fl_value_new_bool(true);
    fl_method_call_respond(
        method_call, FL_METHOD_RESPONSE(fl_method_success_response_new(result)),
        nullptr);
    return;
  }
  if (strcmp(method, "set_input") == 0) {
    std::vector<double> flat;
    if (fl_value_get_type(args) == FL_VALUE_TYPE_LIST) {
      const size_t n = fl_value_get_length(args);
      flat.reserve(n);
      for (size_t i = 0; i < n; i++) {
        flat.push_back(fl_value_get_float(fl_value_get_list_value(args, i)));
      }
    }
    if (window != nullptr) {
      rune_layer_shell_set_input(window, flat.data(), flat.size() / 4);
    }
    g_autoptr(FlValue) result = fl_value_new_bool(true);
    fl_method_call_respond(
        method_call, FL_METHOD_RESPONSE(fl_method_success_response_new(result)),
        nullptr);
    return;
  }
  if (strcmp(method, "show_window") == 0) {
    rune_window_show(window);
    g_autoptr(FlValue) result = fl_value_new_bool(true);
    fl_method_call_respond(
        method_call, FL_METHOD_RESPONSE(fl_method_success_response_new(result)),
        nullptr);
    return;
  }
  if (strcmp(method, "detach") == 0) {
    rune_layer_shell_detach(window);
    g_autoptr(FlValue) result = fl_value_new_bool(true);
    fl_method_call_respond(
        method_call, FL_METHOD_RESPONSE(fl_method_success_response_new(result)),
        nullptr);
    return;
  }
  fl_method_call_respond_not_implemented(method_call, nullptr);
}

// Boots the isolated assistant window: transparent, frameless, non-activating,
// born at the fixed overlay size, with no plugins, bitsdojo or header bar. The
// child's Dart side places it and asks for show_window once it is ready.
static void my_application_activate_assistant(MyApplication* self) {
  GtkWindow* window =
      GTK_WINDOW(gtk_application_window_new(GTK_APPLICATION(self)));
  self->assistant_window = window;
  gtk_window_set_title(window, "Rune Assistant");
  // Wayland honours the decoration flag only while the surface is created, so
  // the window has to be born frameless.
  gtk_window_set_decorated(window, FALSE);
  gtk_window_set_accept_focus(window, FALSE);
  gtk_window_set_skip_taskbar_hint(window, TRUE);
  gtk_window_set_keep_above(window, TRUE);
  gtk_window_set_default_size(window, 340, 360);
  // GTK fills an ordinary window with the theme background; only an app
  // paintable window with an RGBA visual leaves what Flutter does not draw
  // transparent.
  gtk_widget_set_app_paintable(GTK_WIDGET(window), TRUE);
  GdkVisual* visual =
      gdk_screen_get_rgba_visual(gtk_widget_get_screen(GTK_WIDGET(window)));
  if (visual != nullptr) {
    gtk_widget_set_visual(GTK_WIDGET(window), visual);
  }

  g_autoptr(FlDartProject) project = fl_dart_project_new();
  fl_dart_project_set_enable_impeller(project, FALSE);
  fl_dart_project_set_dart_entrypoint_arguments(project,
                                                self->dart_entrypoint_arguments);
  FlView* view = fl_view_new(project);
  const GdkRGBA transparent = {0.0, 0.0, 0.0, 0.0};
  fl_view_set_background_color(view, &transparent);
  gtk_container_add(GTK_CONTAINER(window), GTK_WIDGET(view));
  gtk_widget_show(GTK_WIDGET(view));

  self->assistant_window_channel = fl_method_channel_new(
      fl_engine_get_binary_messenger(fl_view_get_engine(view)),
      "ci.not.rune/assistant_window",
      FL_METHOD_CODEC(fl_standard_method_codec_new()));
  fl_method_channel_set_method_call_handler(self->assistant_window_channel,
                                            assistant_window_method_call_handler,
                                            self, nullptr);

  g_signal_connect(window, "delete-event",
                   G_CALLBACK(on_assistant_delete_event), self);
  GdkDisplay* display = gdk_display_get_default();
  g_signal_connect_object(display, "monitor-added",
                          G_CALLBACK(on_assistant_monitors_changed), self,
                          static_cast<GConnectFlags>(0));
  g_signal_connect_object(display, "monitor-removed",
                          G_CALLBACK(on_assistant_monitors_changed), self,
                          static_cast<GConnectFlags>(0));
  const int monitors = gdk_display_get_n_monitors(display);
  for (int i = 0; i < monitors; i++) {
    GdkMonitor* monitor = gdk_display_get_monitor(display, i);
    if (monitor != nullptr) {
      g_signal_connect_object(monitor, "notify::scale-factor",
                              G_CALLBACK(on_assistant_scale_changed), self,
                              static_cast<GConnectFlags>(0));
    }
  }

  // The overlay role must exist before the window maps: its map-time commit is
  // only legal once a configure has been acked.
  rune_layer_shell_attach(window);
  rune_layer_shell_set_closed_handler(window, on_assistant_surface_closed,
                                      self);
  // Realize the Flutter view so the engine starts the Dart isolate before the
  // window is mapped: Dart reads stdin, positions the window and then calls
  // show_window.
  gtk_widget_realize(GTK_WIDGET(view));
}

// Implements GApplication::activate.
static void my_application_activate(GApplication* application) {
  MyApplication* self = MY_APPLICATION(application);

  if (self->assistant_mode) {
    my_application_activate_assistant(self);
    return;
  }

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

  // Initialize bitsdojo window with a sane default size matching the "normal"
  // preset so Wayland/GTK never maps a degenerate 0x0 surface.
  gtk_window_set_default_size(window, 1280, 720);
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
  g_clear_object(&self->assistant_window_channel);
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

MyApplication* my_application_new(gboolean assistant_mode) {
  const gchar* flatpak_application_id = g_getenv("FLATPAK_ID");

  // The assistant child must never register as the running Rune instance: a
  // unique application would forward its activation to the main process and
  // exit instead of booting its own window.
  MyApplication* self = MY_APPLICATION(g_object_new(
      my_application_get_type(), "application-id",
      g_strcmp0(flatpak_application_id, "") > 0 ? flatpak_application_id
                                                : APPLICATION_ID,
      "flags",
      assistant_mode ? G_APPLICATION_NON_UNIQUE
                     : static_cast<GApplicationFlags>(0),
      nullptr));
  self->assistant_mode = assistant_mode;
  return self;
}
