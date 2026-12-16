#include "./gtk_utils.h"

namespace bitsdojo_window {

void gtk_container_children_callback(GtkWidget *widget, gpointer client_data) {
    GList **children;
    children = (GList **)client_data;
    *children = g_list_prepend(*children, widget);
}

GList *gtk_container_get_all_children(GtkContainer *container) {
    GList *children = NULL;
    gtk_container_forall(container, gtk_container_children_callback, &children);
    return children;
}

GdkCursorType edgeToCursor(GdkWindowEdge edge) {
    switch (edge) {
        case GDK_WINDOW_EDGE_NORTH_WEST:
            return GDK_TOP_LEFT_CORNER;
        case GDK_WINDOW_EDGE_NORTH:
            return GDK_TOP_SIDE;
        case GDK_WINDOW_EDGE_NORTH_EAST:
            return GDK_TOP_RIGHT_CORNER;
        case GDK_WINDOW_EDGE_WEST:
            return GDK_LEFT_SIDE;
        case GDK_WINDOW_EDGE_EAST:
            return GDK_RIGHT_SIDE;
        case GDK_WINDOW_EDGE_SOUTH_WEST:
            return GDK_BOTTOM_LEFT_CORNER;
        case GDK_WINDOW_EDGE_SOUTH:
            return GDK_BOTTOM_SIDE;
        case GDK_WINDOW_EDGE_SOUTH_EAST:
            return GDK_BOTTOM_RIGHT_CORNER;
        default:
            return GDK_LAST_CURSOR;
    }
    return GDK_LAST_CURSOR;
}

const gchar *getCursorForEdge(GdkWindowEdge edge) {
    switch (edge) {
        case GDK_WINDOW_EDGE_NORTH_WEST:
            return "nw-resize";
        case GDK_WINDOW_EDGE_NORTH:
            return "n-resize";
        case GDK_WINDOW_EDGE_NORTH_EAST:
            return "ne-resize";
        case GDK_WINDOW_EDGE_EAST:
            return "e-resize";
        case GDK_WINDOW_EDGE_SOUTH_EAST:
            return "se-resize";
        case GDK_WINDOW_EDGE_SOUTH:
            return "s-resize";
        case GDK_WINDOW_EDGE_SOUTH_WEST:
            return "sw-resize";
        case GDK_WINDOW_EDGE_WEST:
            return "w-resize";
        default:
            return "default";
    }
}

bool getWindowEdge(int width, int height, gdouble x, double y,
                   GdkWindowEdge *edge, int margin) {
    if (x < margin) {
        if (y < margin) {
            *edge = GDK_WINDOW_EDGE_NORTH_WEST;
        } else if (y < height - margin) {
            *edge = GDK_WINDOW_EDGE_WEST;
        } else {
            *edge = GDK_WINDOW_EDGE_SOUTH_WEST;
        }
        return true;
    } else if (x > width - margin) {
        if (y < margin) {
            *edge = GDK_WINDOW_EDGE_NORTH_EAST;
        } else if (y < height - margin) {
            *edge = GDK_WINDOW_EDGE_EAST;
        } else {
            *edge = GDK_WINDOW_EDGE_SOUTH_EAST;
        }
        return true;
    } else {
        if (y < margin) {
            *edge = GDK_WINDOW_EDGE_NORTH;
        } else if (y < height - margin) {
            return false;
        } else {
            *edge = GDK_WINDOW_EDGE_SOUTH;
        }
        return true;
    }
    return false;
}

void getMousePositionOnScreen(GtkWindow *window, gint *x, gint *y) {
    auto screen = gtk_window_get_screen(window);
    auto display = gdk_screen_get_display(screen);
    auto seat = gdk_display_get_default_seat(display);
    auto device = gdk_seat_get_pointer(seat);
    gdk_device_get_position(device, nullptr, x, y);
}

void getScreenRectForWindow(GtkWindow *window, GdkRectangle *rect) {
    if (rect == nullptr) {
        return;
    }
    *rect = GdkRectangle{};
    if (window == nullptr) {
        return;
    }
    GdkWindow *gdw = gtk_widget_get_window(GTK_WIDGET(window));
    GdkScreen *screen = gtk_window_get_screen(window);
    if (gdw == nullptr || screen == nullptr) {
        return;
    }
    GdkDisplay *display = gdk_screen_get_display(screen);
    if (display == nullptr) {
        return;
    }
    GdkMonitor *monitor = gdk_display_get_monitor_at_window(display, gdw);
    if (monitor == nullptr) {
        return;
    }
    gdk_monitor_get_geometry(monitor, rect);
}

void getScaleFactorForWindow(GtkWindow *window, gint *scaleFactor) {
    if (scaleFactor == nullptr) {
        return;
    }
    *scaleFactor = 1;
    if (window == nullptr) {
        return;
    }
    GdkWindow *gdw = gtk_widget_get_window(GTK_WIDGET(window));
    GdkScreen *screen = gtk_window_get_screen(window);
    if (gdw == nullptr || screen == nullptr) {
        return;
    }
    GdkDisplay *display = gdk_screen_get_display(screen);
    if (display == nullptr) {
        return;
    }
    GdkMonitor *monitor = gdk_display_get_monitor_at_window(display, gdw);
    if (monitor == nullptr) {
        return;
    }
    *scaleFactor = gdk_monitor_get_scale_factor(monitor);
}

namespace {
GdkEvent* createPointerEvent(GtkWidget* widget, const GdkEvent* source,
                             GdkEventType type) {
    GdkWindow* window = gtk_widget_get_window(widget);
    if (window == nullptr || source == nullptr) return nullptr;
    GdkDevice* device = gdk_event_get_device(source);
    if (device == nullptr) return nullptr;

    GdkEvent* event = gdk_event_new(type);
    event->any.window = GDK_WINDOW(g_object_ref(window));
    event->any.send_event = TRUE;
    gdk_event_set_device(event, device);
    GdkDevice* sourceDevice = gdk_event_get_source_device(source);
    if (sourceDevice != nullptr) gdk_event_set_source_device(event, sourceDevice);
    return event;
}
}  // namespace

void emitMouseMoveEvent(GtkWidget* widget, const GdkEvent* source, int x, int y) {
    GdkEvent* event = createPointerEvent(widget, source, GDK_MOTION_NOTIFY);
    if (event == nullptr) return;
    event->motion.x = x;
    event->motion.y = y;
    event->motion.time = gdk_event_get_time(source);
    GdkModifierType state = static_cast<GdkModifierType>(0);
    gdk_event_get_state(source, &state);
    event->motion.state = state;
    gdk_event_get_root_coords(source, &event->motion.x_root, &event->motion.y_root);
    gboolean result = FALSE;
    g_signal_emit_by_name(widget, "motion-notify-event", event, &result);
    gdk_event_free(event);
}

void emitMouseReleaseEvent(GtkWidget* widget, const GdkEvent* source,
                           const GdkEventButton* pressed) {
    GdkEvent* event = createPointerEvent(widget, source, GDK_BUTTON_RELEASE);
    if (event == nullptr) return;
    event->button.x = pressed->x;
    event->button.y = pressed->y;
    event->button.button = pressed->button;
    event->button.time = gdk_event_get_time(source);
    GdkModifierType state = static_cast<GdkModifierType>(0);
    gdk_event_get_state(source, &state);
    event->button.state = state;
    gdk_event_get_root_coords(source, &event->button.x_root, &event->button.y_root);
    gboolean result = FALSE;
    g_signal_emit_by_name(widget, "button-release-event", event, &result);
    gdk_event_free(event);
}

}  // namespace bitsdojo_window