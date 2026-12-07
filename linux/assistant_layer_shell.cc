#include "assistant_layer_shell.h"

#ifdef GDK_WINDOWING_WAYLAND

#include <gdk/gdkwayland.h>
#include <wayland-client.h>

#include <array>
#include <cstring>
#include <vector>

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
  // wlr-layer-shell rejects any commit before the first ack_configure, so the
  // surface stays uncommitted until a configure has been acked.
  bool configured;
  // Surface-local logical rects that accept pointer input; everything else on
  // the transparent overlay clicks through to the windows below.
  std::vector<std::array<double, 4>> input;
};

struct wl_proxy* layer_shell_global = nullptr;
struct wl_compositor* compositor_global = nullptr;

void registry_global(void* data,
                     struct wl_registry* registry,
                     uint32_t name,
                     const char* interface,
                     uint32_t version) {
  (void)version;
  if (strcmp(interface, "zwlr_layer_shell_v1") == 0) {
    auto* found = static_cast<int*>(data);
    *found = static_cast<int>(name);
    return;
  }
  if (strcmp(interface, "wl_compositor") == 0 && compositor_global == nullptr) {
    compositor_global = static_cast<struct wl_compositor*>(
        wl_registry_bind(registry, name, &wl_compositor_interface, 4));
  }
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

void arm_frame(LayerState* state);
void apply_input(LayerState* state);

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
  (void)width;
  (void)height;
  if (state->wl_surface == nullptr) {
    return;
  }
  const bool first = !state->configured;
  state->configured = true;
  if (first) {
    apply_input(state);
    arm_frame(state);
  }
  // The acked state only takes effect on the next commit, but committing here
  // behind GDK's back corrupts its cairo staging bookkeeping (gtk-layer-shell
  // issue #51). A redraw makes GDK itself attach and commit the window.
  gtk_widget_queue_draw(GTK_WIDGET(state->window));
}

void surface_closed(void* data,
                    struct zwlr_layer_surface_v1* surface) {
  auto* state = static_cast<LayerState*>(data);
  state->surface = nullptr;
  state->configured = false;
  if (state->frame_cb != nullptr) {
    wl_callback_destroy(state->frame_cb);
    state->frame_cb = nullptr;
  }
  wl_proxy_destroy(reinterpret_cast<struct wl_proxy*>(surface));
  g_warning("Compositor closed the assistant layer surface");
}

struct zwlr_layer_surface_v1_listener {
  void (*configure)(void*, struct zwlr_layer_surface_v1*, uint32_t, uint32_t,
                    uint32_t);
  void (*closed)(void*, struct zwlr_layer_surface_v1*);
};

struct zwlr_layer_surface_v1_listener surface_listener = {
    surface_configure, surface_closed};

void frame_done(void* data, struct wl_callback* callback, uint32_t time) {
  auto* state = static_cast<LayerState*>(data);
  wl_callback_destroy(callback);
  state->frame_cb = nullptr;
  (void)time;
  if (state->surface == nullptr) {
    return;
  }
  // The engine renders into a sync-mode wl_subsurface of this surface, whose
  // pending state only takes effect when the parent commits. GTK never redraws
  // a static window on its own, so each frame callback queues a redraw: GDK
  // then commits the parent itself, keeping its buffer bookkeeping intact.
  arm_frame(state);
  gtk_widget_queue_draw(GTK_WIDGET(state->window));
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
  // No commit here: wlr-layer-shell only accepts a commit after the configure
  // these requests provoke has been acked, which surface_configure does.
}

// Restrict pointer input to the character and bubble boxes; the transparent
// remainder of the overlay must click through. An empty list means no input at
// all, a null region would mean the whole surface.
void apply_input(LayerState* state) {
  if (state->wl_surface == nullptr || compositor_global == nullptr) {
    return;
  }
  struct wl_region* region = wl_compositor_create_region(compositor_global);
  for (const auto& rect : state->input) {
    wl_region_add(region, static_cast<int32_t>(rect[0]),
                  static_cast<int32_t>(rect[1]), static_cast<int32_t>(rect[2]),
                  static_cast<int32_t>(rect[3]));
  }
  wl_surface_set_input_region(state->wl_surface, region);
  wl_region_destroy(region);
}

void on_realize(GtkWidget* widget, gpointer data) {
  (void)data;
  gdk_wayland_window_set_use_custom_surface(gtk_widget_get_window(widget));
}

// Gives the surface its overlay role and waits for the first configure. GDK
// attaches a buffer and commits as soon as the window maps, and wlr-layer-shell
// rejects any commit before the first ack_configure, so the role and its ack
// must both exist before the map: the roundtrip here dispatches the configure
// and acks it while the window is still unmapped.
void create_role(LayerState* state) {
  struct wl_surface* surface = state->wl_surface;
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
  // The compositor answers the first configure only after a commit, and a
  // commit carrying a buffer before that configure is a protocol error. This
  // commit carries the null buffer attached above, so it is the legal one.
  wl_surface_commit(surface);
  wl_display_roundtrip(
      gdk_wayland_display_get_wl_display(gdk_display_get_default()));
}

// GDK installs its own whole-surface input region while mapping, which would
// undo the click-through region; re-apply ours once the map has settled.
gboolean apply_input_idle(gpointer data) {
  auto* state = static_cast<LayerState*>(data);
  if (state->surface != nullptr && state->wl_surface != nullptr &&
      state->configured) {
    apply_input(state);
    gtk_widget_queue_draw(GTK_WIDGET(state->window));
  }
  return G_SOURCE_REMOVE;
}

// GDK recomputes the input region from its own (offset) view of the child
// allocation when the window is sized, after the size-allocate handlers run;
// that region lands partly outside the surface and steals the click-through.
// An idle scheduled here re-applies our rects once GDK has had its last word.
void on_size_allocate(GtkWidget* widget, GdkRectangle* allocation,
                      gpointer data) {
  (void)widget;
  (void)allocation;
  auto* state = static_cast<LayerState*>(data);
  if (state->surface != nullptr && state->wl_surface != nullptr &&
      state->configured) {
    g_idle_add(apply_input_idle, state);
  }
}

void on_map(GtkWidget* widget, gpointer data) {
  auto* state = static_cast<LayerState*>(data);
  state->wl_surface =
      gdk_wayland_window_get_wl_surface(gtk_widget_get_window(widget));
  // A re-map after an unmap finds the role destroyed; build it again before
  // GDK's map-time commit.
  if (state->surface == nullptr && state->wl_surface != nullptr) {
    create_role(state);
  }
  g_idle_add(apply_input_idle, state);
}

// Destroys the frame callback and the layer role while the wl_surface is still
// alive. wlr-layer-shell requires the role object to die before its surface, so
// this must run before GDK destroys the surface (on unmap, or on an explicit
// detach ahead of window destruction).
void teardown_role(LayerState* state) {
  if (state->frame_cb != nullptr) {
    wl_callback_destroy(state->frame_cb);
    state->frame_cb = nullptr;
  }
  if (state->surface != nullptr) {
    auto* proxy = reinterpret_cast<struct wl_proxy*>(state->surface);
    if (state->wl_surface != nullptr) {
      wl_proxy_marshal_flags(proxy, 7, nullptr, wl_proxy_get_version(proxy), 0);
    }
    wl_proxy_destroy(proxy);
    state->surface = nullptr;
  }
  state->configured = false;
}

void on_unmap(GtkWidget* widget, gpointer data) {
  auto* state = static_cast<LayerState*>(data);
  (void)widget;
  // The unmap signal precedes GDK's wl_surface destroy, so the role object must
  // be destroyed here first: destroying a surface that still carries a role is
  // a protocol error that kills the whole connection.
  teardown_role(state);
  state->wl_surface = nullptr;
}

void state_destroy(gpointer data) {
  auto* state = static_cast<LayerState*>(data);
  teardown_role(state);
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
  gint width = 0;
  gint height = 0;
  gtk_window_get_size(window, &width, &height);
  state->width = width > 0 ? width : 240;
  state->height = height > 0 ? height : 220;
  g_object_set_data_full(G_OBJECT(window), kStateKey, state, state_destroy);
  g_signal_connect(window, "realize", G_CALLBACK(on_realize), state);
  g_signal_connect(window, "map", G_CALLBACK(on_map), state);
  g_signal_connect(window, "unmap", G_CALLBACK(on_unmap), state);
  g_signal_connect(window, "size-allocate", G_CALLBACK(on_size_allocate),
                   state);
  // The role must exist before GDK maps the window: its map-time commit is
  // only legal once a configure has been acked, and a mapped surface already
  // carries an xdg_toplevel role we cannot replace.
  if (!gtk_widget_get_realized(GTK_WIDGET(window))) {
    gtk_widget_realize(GTK_WIDGET(window));
  }
  on_realize(GTK_WIDGET(window), state);
  state->wl_surface = gdk_wayland_window_get_wl_surface(
      gtk_widget_get_window(GTK_WIDGET(window)));
  if (state->wl_surface == nullptr) {
    return FALSE;
  }
  create_role(state);
  return state->surface != nullptr;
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
  // The new double-buffered state needs a commit; let GDK perform it via a
  // redraw rather than committing its surface ourselves.
  gtk_widget_queue_draw(GTK_WIDGET(window));
}

void rune_layer_shell_set_input(GtkWindow* window,
                                const double* rects,
                                size_t count) {
  LayerState* state = state_of(window);
  if (state == nullptr) {
    return;
  }
  state->input.clear();
  state->input.reserve(count);
  for (size_t i = 0; i < count; i++) {
    state->input.push_back({rects[i * 4], rects[i * 4 + 1], rects[i * 4 + 2],
                            rects[i * 4 + 3]});
  }
  apply_input(state);
  if (state->configured && state->wl_surface != nullptr) {
    gtk_widget_queue_draw(GTK_WIDGET(window));
  }
}

void rune_layer_shell_detach(GtkWindow* window) {
  LayerState* state = state_of(window);
  if (state == nullptr) {
    return;
  }
  // A window destroyed while still mapped never gets an unmap ahead of GDK's
  // surface destroy, so the role must be torn down here, before the caller
  // destroys the window. GDK owns the surface itself; only the role dies now.
  teardown_role(state);
}

namespace {

constexpr char kMainVisibilityKey[] = "rune-main-window-visibility";
constexpr guint kMainFrameTimeoutMs = 120;
constexpr guint kMainOccludedFlushMs = 250;

struct MainVisibilityState {
  GtkWindow* window;
  GdkFrameClock* clock;
  gulong before_paint_handler;
  struct wl_surface* wl_surface;
  struct wl_callback* frame_cb;
  guint timeout_id;
  guint flush_id;
  bool occluded;
  void (*on_visibility_changed)(gboolean visible, gpointer user_data);
  gpointer user_data;
};

void main_visibility_clear_timers(MainVisibilityState* state) {
  if (state->timeout_id != 0) {
    g_source_remove(state->timeout_id);
    state->timeout_id = 0;
  }
  if (state->flush_id != 0) {
    g_source_remove(state->flush_id);
    state->flush_id = 0;
  }
}

void main_visibility_clear_frame_cb(MainVisibilityState* state) {
  if (state->frame_cb != nullptr) {
    wl_callback_destroy(state->frame_cb);
    state->frame_cb = nullptr;
  }
}

void main_visibility_commit_parent(MainVisibilityState* state) {
  if (state->wl_surface == nullptr) {
    return;
  }
  wl_surface_commit(state->wl_surface);
  GdkDisplay* display = gdk_display_get_default();
  if (display != nullptr && GDK_IS_WAYLAND_DISPLAY(display)) {
    struct wl_display* wl_display = gdk_wayland_display_get_wl_display(display);
    if (wl_display != nullptr) {
      wl_display_flush(wl_display);
    }
  }
}

void on_main_frame_done(void* data,
                        struct wl_callback* callback,
                        uint32_t time) {
  auto* state = static_cast<MainVisibilityState*>(data);
  (void)time;
  wl_callback_destroy(callback);
  if (state->frame_cb == callback) {
    state->frame_cb = nullptr;
  }
  main_visibility_clear_timers(state);
  if (state->occluded) {
    state->occluded = false;
    if (state->on_visibility_changed != nullptr) {
      state->on_visibility_changed(TRUE, state->user_data);
    }
    if (state->window != nullptr) {
      gtk_widget_queue_draw(GTK_WIDGET(state->window));
    }
  }
}

const struct wl_callback_listener main_frame_listener = {on_main_frame_done};

gboolean on_main_occluded_flush(gpointer data) {
  auto* state = static_cast<MainVisibilityState*>(data);
  if (!state->occluded || state->wl_surface == nullptr) {
    state->flush_id = 0;
    return G_SOURCE_REMOVE;
  }
  // While the main window is off-screen, GDK's frame clock is paused waiting
  // for a frame callback that will not arrive. Committing the parent surface
  // applies any pending sync-mode subsurface buffer so the compositor releases
  // the previous EGL buffer instead of deadlocking the shared raster thread.
  main_visibility_commit_parent(state);
  return G_SOURCE_CONTINUE;
}

gboolean on_main_frame_timeout(gpointer data) {
  auto* state = static_cast<MainVisibilityState*>(data);
  state->timeout_id = 0;
  if (state->frame_cb == nullptr || state->wl_surface == nullptr) {
    return G_SOURCE_REMOVE;
  }
  if (!state->occluded) {
    state->occluded = true;
    if (state->on_visibility_changed != nullptr) {
      state->on_visibility_changed(FALSE, state->user_data);
    }
  }
  main_visibility_commit_parent(state);
  if (state->flush_id == 0) {
    state->flush_id =
        g_timeout_add(kMainOccludedFlushMs, on_main_occluded_flush, state);
  }
  return G_SOURCE_REMOVE;
}

void on_main_before_paint(GdkFrameClock* clock, gpointer data) {
  (void)clock;
  auto* state = static_cast<MainVisibilityState*>(data);
  if (state->wl_surface == nullptr || state->frame_cb != nullptr) {
    return;
  }
  // Attach the probe callback right before GDK paints and commits the parent
  // surface itself, so we never commit behind GDK's back while it is drawing.
  state->frame_cb = wl_surface_frame(state->wl_surface);
  wl_callback_add_listener(state->frame_cb, &main_frame_listener, state);
  if (state->timeout_id == 0) {
    state->timeout_id =
        g_timeout_add(kMainFrameTimeoutMs, on_main_frame_timeout, state);
  }
}

void main_visibility_detach_clock(MainVisibilityState* state) {
  if (state->clock != nullptr && state->before_paint_handler != 0) {
    g_signal_handler_disconnect(state->clock, state->before_paint_handler);
  }
  state->before_paint_handler = 0;
  state->clock = nullptr;
}

void main_visibility_attach_surface(MainVisibilityState* state) {
  GdkWindow* gdk_window = gtk_widget_get_window(GTK_WIDGET(state->window));
  if (gdk_window == nullptr) {
    return;
  }
  state->wl_surface = gdk_wayland_window_get_wl_surface(gdk_window);
  main_visibility_detach_clock(state);
  GdkFrameClock* clock = gdk_window_get_frame_clock(gdk_window);
  if (clock != nullptr) {
    state->clock = clock;
    state->before_paint_handler = g_signal_connect(
        clock, "before-paint", G_CALLBACK(on_main_before_paint), state);
  }
}

void on_main_map(GtkWidget* widget, gpointer data) {
  (void)widget;
  auto* state = static_cast<MainVisibilityState*>(data);
  main_visibility_clear_timers(state);
  main_visibility_clear_frame_cb(state);
  main_visibility_attach_surface(state);
  if (state->occluded) {
    state->occluded = false;
    if (state->on_visibility_changed != nullptr) {
      state->on_visibility_changed(TRUE, state->user_data);
    }
  }
}

void on_main_unmap(GtkWidget* widget, gpointer data) {
  (void)widget;
  auto* state = static_cast<MainVisibilityState*>(data);
  main_visibility_clear_timers(state);
  main_visibility_clear_frame_cb(state);
  main_visibility_detach_clock(state);
  state->wl_surface = nullptr;
}

void main_visibility_destroy(gpointer data) {
  auto* state = static_cast<MainVisibilityState*>(data);
  main_visibility_clear_timers(state);
  main_visibility_clear_frame_cb(state);
  main_visibility_detach_clock(state);
  state->wl_surface = nullptr;
  state->window = nullptr;
  g_free(state);
}

}  // namespace

void rune_main_window_watch_visibility(
    GtkWindow* window,
    void (*on_visibility_changed)(gboolean visible, gpointer user_data),
    gpointer user_data) {
  if (window == nullptr ||
      !GDK_IS_WAYLAND_DISPLAY(gdk_display_get_default())) {
    return;
  }
  auto* state = g_new0(MainVisibilityState, 1);
  state->window = window;
  state->on_visibility_changed = on_visibility_changed;
  state->user_data = user_data;
  g_object_set_data_full(G_OBJECT(window), kMainVisibilityKey, state,
                         main_visibility_destroy);
  g_signal_connect(window, "map", G_CALLBACK(on_main_map), state);
  g_signal_connect(window, "unmap", G_CALLBACK(on_main_unmap), state);
  if (gtk_widget_get_mapped(GTK_WIDGET(window))) {
    main_visibility_attach_surface(state);
  }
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

void rune_layer_shell_set_input(GtkWindow* window,
                                const double* rects,
                                size_t count) {
  (void)window;
  (void)rects;
  (void)count;
}

void rune_layer_shell_detach(GtkWindow* window) { (void)window; }

void rune_main_window_watch_visibility(
    GtkWindow* window,
    void (*on_visibility_changed)(gboolean visible, gpointer user_data),
    gpointer user_data) {
  (void)window;
  (void)on_visibility_changed;
  (void)user_data;
}

#endif  // GDK_WINDOWING_WAYLAND

std::vector<double> rune_display_info() {
  std::vector<double> out;
  GdkDisplay* display = gdk_display_get_default();
  if (display == nullptr) {
    return out;
  }
  GdkMonitor* primary = gdk_display_get_primary_monitor(display);
  const int count = gdk_display_get_n_monitors(display);
  for (int i = 0; i < count; i++) {
    GdkMonitor* monitor = gdk_display_get_monitor(display, i);
    if (monitor == nullptr) {
      continue;
    }
    GdkRectangle geometry{};
    GdkRectangle workarea{};
    gdk_monitor_get_geometry(monitor, &geometry);
    gdk_monitor_get_workarea(monitor, &workarea);
    int scale = gdk_monitor_get_scale_factor(monitor);
    if (scale < 1) {
      scale = 1;
    }
    const bool is_primary = primary != nullptr ? monitor == primary : i == 0;
    const double row[] = {
        static_cast<double>(geometry.x),   static_cast<double>(geometry.y),
        static_cast<double>(geometry.width),
        static_cast<double>(geometry.height),
        static_cast<double>(workarea.x),   static_cast<double>(workarea.y),
        static_cast<double>(workarea.width),
        static_cast<double>(workarea.height),
        static_cast<double>(scale),        is_primary ? 1.0 : 0.0};
    out.insert(out.end(), row, row + 10);
  }
  return out;
}

void rune_window_show(GtkWindow* window) {
  if (window == nullptr) {
    return;
  }
  gtk_window_set_accept_focus(window, FALSE);
  gtk_window_set_skip_taskbar_hint(window, TRUE);
  gtk_window_set_keep_above(window, TRUE);
  gtk_widget_show(GTK_WIDGET(window));
}

void rune_window_move(GtkWindow* window, double x, double y) {
  if (window == nullptr) {
    return;
  }
  gtk_window_move(window, static_cast<gint>(x), static_cast<gint>(y));
}