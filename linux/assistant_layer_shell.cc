#include "assistant_layer_shell.h"

#ifdef GDK_WINDOWING_WAYLAND

#include <gdk/gdkwayland.h>
#include <wayland-client.h>

#include <cstring>

// The layer-shell protocol is not in wayland-client's generated headers, so the
// two interfaces it needs are described here the way wayland-scanner would.
static const struct wl_message layer_surface_requests[] = {
    {"set_size", "uu", nullptr},
    {"set_anchor", "u", nullptr},
    {"set_exclusive_zone", "i", nullptr},
    {"set_margin", "iiii", nullptr},
    {"set_keyboard_interactivity", "u", nullptr},
    {"get_popup", "o", nullptr},
    {"ack_configure", "u", nullptr},
    {"destroy", "", nullptr},
};

static const struct wl_message layer_surface_events[] = {
    {"configure", "uuu", nullptr},
    {"closed", "", nullptr},
};

static const struct wl_interface layer_surface_interface = {
    "zwlr_layer_surface_v1", 4, 8, layer_surface_requests, 2,
    layer_surface_events};

// message->types is indexed by argument position; the new_id slot must name its
// interface or the debug printer dereferences a null table.
static const struct wl_interface* layer_shell_get_types[] = {
    &layer_surface_interface, &wl_surface_interface, &wl_output_interface,
    nullptr, nullptr};

static const struct wl_message layer_shell_requests[] = {
    {"get_layer_surface", "no?ous", layer_shell_get_types},
    {"destroy", "", nullptr},
};

static const struct wl_interface layer_shell_interface = {
    "zwlr_layer_shell_v1", 4, 2, layer_shell_requests, 0, nullptr};

namespace {

constexpr uint32_t kLayerOverlay = 3;
constexpr uint32_t kAnchorTopLeft = 1 | 4;
constexpr uint32_t kKeyboardNone = 0;
constexpr char kNamespace[] = "rune-assistant";
constexpr char kStateKey[] = "rune-assistant-layer-shell";

struct LayerState {
  GtkWindow* window;
  struct wl_surface* wl_surface;
  struct zwlr_layer_surface_v1* surface;
  struct wl_callback* frame_cb;
  double x, y, width, height;
};

struct wl_proxy* layer_shell_global = nullptr;

void registry_global(void* data,
                     struct wl_registry* registry,
                     uint32_t name,
                     const char* interface,
                     uint32_t version) {
  if (strcmp(interface, "zwlr_layer_shell_v1") != 0) {
    return;
  }
  auto* found = static_cast<int*>(data);
  *found = static_cast<int>(name);
  (void)registry;
  (void)version;
}

void registry_global_remove(void* data,
                            struct wl_registry* registry,
                            uint32_t name) {
  (void)data;
  (void)registry;
  (void)name;
}

const struct wl_registry_listener registry_listener = {
    registry_global, registry_global_remove};

struct wl_proxy* bind_layer_shell() {
  if (layer_shell_global != nullptr) {
    return layer_shell_global;
  }
  struct wl_display* display =
      gdk_wayland_display_get_wl_display(gdk_display_get_default());
  if (display == nullptr) {
    return nullptr;
  }
  struct wl_registry* registry = wl_display_get_registry(display);
  int name = -1;
  wl_registry_add_listener(registry, &registry_listener, &name);
  wl_display_roundtrip(display);
  if (name >= 0) {
    layer_shell_global = static_cast<struct wl_proxy*>(
        wl_registry_bind(registry, static_cast<uint32_t>(name),
                         &layer_shell_interface, 1));
  }
  wl_registry_destroy(registry);
  return layer_shell_global;
}

void surface_configure(void* data,
                       struct zwlr_layer_surface_v1* surface,
                       uint32_t serial,
                       uint32_t width,
                       uint32_t height) {
  auto* state = static_cast<LayerState*>(data);
  wl_proxy_marshal_flags(reinterpret_cast<struct wl_proxy*>(surface), 6,
                         nullptr,
                         wl_proxy_get_version(
                             reinterpret_cast<struct wl_proxy*>(surface)),
                         0, serial);
  (void)state;
  (void)width;
  (void)height;
}

void surface_closed(void* data,
                    struct zwlr_layer_surface_v1* surface) {
  auto* state = static_cast<LayerState*>(data);
  state->surface = nullptr;
  if (state->frame_cb != nullptr) {
    wl_callback_destroy(state->frame_cb);
    state->frame_cb = nullptr;
  }
  g_warning("Compositor closed the assistant layer surface");
  (void)surface;
}

struct zwlr_layer_surface_v1_listener {
  void (*configure)(void*, struct zwlr_layer_surface_v1*, uint32_t, uint32_t,
                    uint32_t);
  void (*closed)(void*, struct zwlr_layer_surface_v1*);
};

struct zwlr_layer_surface_v1_listener surface_listener = {
    surface_configure, surface_closed};

void arm_frame(LayerState* state);

void frame_done(void* data, struct wl_callback* callback, uint32_t time) {
  auto* state = static_cast<LayerState*>(data);
  wl_callback_destroy(callback);
  state->frame_cb = nullptr;
  (void)time;
  if (state->surface == nullptr) {
    return;
  }
  // The engine renders into a sync-mode wl_subsurface of this surface, whose
  // pending state only takes effect when the parent commits. GTK never draws
  // on the parent itself, so drive the commits from a frame callback loop.
  wl_surface_commit(state->wl_surface);
  arm_frame(state);
}

const struct wl_callback_listener frame_listener = {frame_done};

void arm_frame(LayerState* state) {
  if (state->surface == nullptr || state->wl_surface == nullptr) {
    return;
  }
  state->frame_cb = wl_surface_frame(state->wl_surface);
  wl_callback_add_listener(state->frame_cb, &frame_listener, state);
}

void send_rect(LayerState* state) {
  if (state->surface == nullptr) {
    return;
  }
  auto* proxy = reinterpret_cast<struct wl_proxy*>(state->surface);
  const uint32_t version = wl_proxy_get_version(proxy);
  wl_proxy_marshal_flags(proxy, 3, nullptr, version, 0,
                         static_cast<int32_t>(state->y), 0, 0,
                         static_cast<int32_t>(state->x));
  wl_proxy_marshal_flags(proxy, 0, nullptr, version, 0,
                         static_cast<uint32_t>(state->width),
                         static_cast<uint32_t>(state->height));
  wl_surface_commit(state->wl_surface);
}

void on_realize(GtkWidget* widget, gpointer data) {
  (void)data;
  gdk_wayland_window_set_use_custom_surface(gtk_widget_get_window(widget));
}

void on_map(GtkWidget* widget, gpointer data) {
  auto* state = static_cast<LayerState*>(data);
  struct wl_surface* surface =
      gdk_wayland_window_get_wl_surface(gtk_widget_get_window(widget));
  state->wl_surface = surface;
  // GDK may have attached a buffer while showing the window; a role cannot be
  // given to a surface that carries one.
  wl_surface_attach(surface, nullptr, 0, 0);
  state->surface = reinterpret_cast<struct zwlr_layer_surface_v1*>(
      wl_proxy_marshal_flags(layer_shell_global, 0, &layer_surface_interface,
                             wl_proxy_get_version(layer_shell_global), 0,
                             nullptr, surface, nullptr, kLayerOverlay,
                             kNamespace));
  if (state->surface == nullptr) {
    return;
  }
  auto* proxy = reinterpret_cast<struct wl_proxy*>(state->surface);
  const uint32_t version = wl_proxy_get_version(proxy);
  wl_proxy_add_listener(proxy,
                        reinterpret_cast<void (**)()>(&surface_listener), state);
  wl_proxy_marshal_flags(proxy, 4, nullptr, version, 0,
                         kKeyboardNone);
  wl_proxy_marshal_flags(proxy, 2, nullptr, version, 0, -1);
  wl_proxy_marshal_flags(proxy, 1, nullptr, version, 0,
                         kAnchorTopLeft);
  send_rect(state);
  wl_surface_commit(surface);
  // The configure is acked asynchronously in surface_configure; blocking on a
  // roundtrip here would fight GDK's own read preparation on this display.
  arm_frame(state);
}

void on_unmap(GtkWidget* widget, gpointer data) {
  auto* state = static_cast<LayerState*>(data);
  (void)widget;
  // GDK's hide path has already destroyed the wl_surface, which takes the
  // layer surface and the frame callback with it; only free the client proxies.
  if (state->frame_cb != nullptr) {
    wl_callback_destroy(state->frame_cb);
    state->frame_cb = nullptr;
  }
  if (state->surface != nullptr) {
    wl_proxy_destroy(reinterpret_cast<struct wl_proxy*>(state->surface));
    state->surface = nullptr;
  }
  state->wl_surface = nullptr;
}

void state_destroy(gpointer data) {
  auto* state = static_cast<LayerState*>(data);
  if (state->frame_cb != nullptr) {
    wl_callback_destroy(state->frame_cb);
  }
  if (state->surface != nullptr) {
    auto* proxy = reinterpret_cast<struct wl_proxy*>(state->surface);
    if (state->wl_surface != nullptr) {
      wl_proxy_marshal_flags(proxy, 7, nullptr,
                             wl_proxy_get_version(proxy), 0);
    }
    wl_proxy_destroy(proxy);
  }
  g_free(state);
}

LayerState* state_of(GtkWindow* window) {
  return static_cast<LayerState*>(
      g_object_get_data(G_OBJECT(window), kStateKey));
}

}  // namespace

gboolean rune_layer_shell_attach(GtkWindow* window) {
  if (window == nullptr || gtk_widget_get_mapped(GTK_WIDGET(window))) {
    return FALSE;
  }
  if (!GDK_IS_WAYLAND_DISPLAY(gdk_display_get_default())) {
    return FALSE;
  }
  if (bind_layer_shell() == nullptr) {
    return FALSE;
  }
  auto* state = g_new0(LayerState, 1);
  state->window = window;
  state->width = 240;
  state->height = 220;
  g_object_set_data_full(G_OBJECT(window), kStateKey, state, state_destroy);
  g_signal_connect(window, "realize", G_CALLBACK(on_realize), state);
  g_signal_connect(window, "map", G_CALLBACK(on_map), state);
  g_signal_connect(window, "unmap", G_CALLBACK(on_unmap), state);
  // The engine realizes the window before Dart can call attach, so the realize
  // signal alone would miss it; the flag must be set before GDK maps the
  // window or GDK gives the surface an xdg_toplevel role we cannot replace.
  if (gtk_widget_get_realized(GTK_WIDGET(window))) {
    on_realize(GTK_WIDGET(window), state);
  }
  return TRUE;
}

void rune_layer_shell_set_rect(GtkWindow* window,
                               double x,
                               double y,
                               double width,
                               double height) {
  LayerState* state = state_of(window);
  if (state == nullptr) {
    return;
  }
  state->x = x;
  state->y = y;
  state->width = width;
  state->height = height;
  send_rect(state);
}

#else  // GDK_WINDOWING_WAYLAND

gboolean rune_layer_shell_attach(GtkWindow* window) {
  (void)window;
  return FALSE;
}

void rune_layer_shell_set_rect(GtkWindow* window,
                               double x,
                               double y,
                               double width,
                               double height) {
  (void)window;
  (void)x;
  (void)y;
  (void)width;
  (void)height;
}

#endif  // GDK_WINDOWING_WAYLAND