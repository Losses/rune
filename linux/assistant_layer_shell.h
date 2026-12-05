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

#endif  // RUNE_ASSISTANT_LAYER_SHELL_H_