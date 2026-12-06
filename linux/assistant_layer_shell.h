#ifndef RUNE_ASSISTANT_LAYER_SHELL_H_
#define RUNE_ASSISTANT_LAYER_SHELL_H_

#include <gtk/gtk.h>

#include <vector>

// Reads every monitor's geometry, work area and scale. GDK is main-thread only,
// so this must run on the GTK main thread (the platform channel handler does);
// the Dart UI isolate must never touch GDK itself. Returns ten doubles per
// monitor, all in logical pixels: geometry x, y, width, height, work area x, y,
// width, height, scale factor, and primary (1 or 0).
std::vector<double> rune_display_info();

// Maps the assistant window without taking focus, kept above other windows and
// out of the taskbar. GTK is main-thread only, so this runs on the GTK main
// thread (the platform channel handler); the Dart UI isolate must not call GDK.
void rune_window_show(GtkWindow* window);

// Moves a plain (non layer-shell) assistant window to a logical-pixel point.
// Main thread only, for the same reason as rune_window_show.
void rune_window_move(GtkWindow* window, double x, double y);

// Gives a GtkWindow the zwlr_layer_shell_v1 overlay role instead of an
// xdg_toplevel, so a wlroots compositor keeps it above other windows, leaves it
// undecorated and lets the client place it. Must be called before the window is
// mapped. Returns false when the session has no layer-shell (X11, GNOME).
gboolean rune_layer_shell_attach(GtkWindow* window);

// Places the attached window at a logical-pixel rect on its output. The rect's
// top left becomes the top and left margins of a top-left anchored surface.
void rune_layer_shell_set_rect(GtkWindow* window,
                               double x,
                               double y,
                               double width,
                               double height);

// Restricts pointer input to the given surface-local logical rects (x, y, width,
// height quadruplets). The transparent remainder of the overlay clicks through.
void rune_layer_shell_set_input(GtkWindow* window,
                                const double* rects,
                                size_t count);

// Destroys the overlay role while the window's surface is still alive. Call this
// before destroying a mapped window: GDK destroys the surface on destroy without
// an unmap first, and a surface destroyed before its role object is a protocol
// error. A no-op when the window was never attached.
void rune_layer_shell_detach(GtkWindow* window);

// Watches the main window's Wayland frame callbacks. When a scrolling or tiling
// compositor (e.g. niri) moves the main window completely off-screen, GDK stops
// committing its parent wl_surface and Flutter's sync-mode wl_subsurface can
// exhaust its EGL buffers and block the shared raster thread (freezing the
// desktop assistant). While occluded, this flushes parent commits so old
// subsurface buffers are released, and notifies the callback of visibility
// changes. A no-op off Wayland.
void rune_main_window_watch_visibility(
    GtkWindow* window,
    void (*on_visibility_changed)(gboolean visible, gpointer user_data),
    gpointer user_data);

#endif  // RUNE_ASSISTANT_LAYER_SHELL_H_