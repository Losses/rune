#ifndef RUNE_ASSISTANT_LAYER_SHELL_H_
#define RUNE_ASSISTANT_LAYER_SHELL_H_

#include <gtk/gtk.h>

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

#endif  // RUNE_ASSISTANT_LAYER_SHELL_H_