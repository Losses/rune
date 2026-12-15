#include "../gtk_utils.h"
#include <gtk/gtk.h>

struct Fixture {
    GtkWidget* window;
    GtkWidget* target;
    GdkEvent* source;
    GdkDevice* device;
    int motions;
    int releases;
    double expected_x;
    double expected_y;
};

static void checkEvent(Fixture* fixture, GdkEvent* event) {
    g_assert_true(gdk_event_get_device(event) == fixture->device);
    g_assert_true(event->any.window == gtk_widget_get_window(fixture->target));
    g_assert_cmpuint(gdk_event_get_time(event), ==, 1234567);
    GdkModifierType state = static_cast<GdkModifierType>(0);
    g_assert_true(gdk_event_get_state(event, &state));
    g_assert_cmpuint(state, ==, GDK_CONTROL_MASK);
    gdouble x = 0, y = 0;
    g_assert_true(gdk_event_get_root_coords(event, &x, &y));
    g_assert_cmpfloat(x, ==, 44);
    g_assert_cmpfloat(y, ==, 55);
    gdouble pressure = 0;
    // Flutter asks for pressure and rotation even for mouse events.
    gdk_event_get_axis(event, GDK_AXIS_PRESSURE, &pressure);
    gdk_event_get_axis(event, GDK_AXIS_ROTATION, &pressure);
}

static gboolean onMotion(GtkWidget*, GdkEventMotion* event, gpointer data) {
    auto fixture = static_cast<Fixture*>(data);
    checkEvent(fixture, reinterpret_cast<GdkEvent*>(event));
    g_assert_cmpfloat(event->x, ==, fixture->expected_x);
    g_assert_cmpfloat(event->y, ==, fixture->expected_y);
    ++fixture->motions;
    return TRUE;
}

static gboolean onRelease(GtkWidget*, GdkEventButton* event, gpointer data) {
    auto fixture = static_cast<Fixture*>(data);
    checkEvent(fixture, reinterpret_cast<GdkEvent*>(event));
    g_assert_cmpuint(event->button, ==, 1);
    g_assert_cmpfloat(event->x, ==, 12);
    g_assert_cmpfloat(event->y, ==, 13);
    ++fixture->releases;
    return TRUE;
}

static void setup(Fixture* fixture, gconstpointer) {
    fixture->window = gtk_window_new(GTK_WINDOW_TOPLEVEL);
    fixture->target = gtk_event_box_new();
    gtk_container_add(GTK_CONTAINER(fixture->window), fixture->target);
    gtk_widget_show_all(fixture->window);
    fixture->device = gdk_seat_get_pointer(gdk_display_get_default_seat(
        gtk_widget_get_display(fixture->target)));
    g_assert_nonnull(fixture->device);
    fixture->source = gdk_event_new(GDK_ENTER_NOTIFY);
    fixture->source->crossing.time = 1234567;
    fixture->source->crossing.state = GDK_CONTROL_MASK;
    fixture->source->crossing.x_root = 44;
    fixture->source->crossing.y_root = 55;
    gdk_event_set_device(fixture->source, fixture->device);
    g_signal_connect(fixture->target, "motion-notify-event", G_CALLBACK(onMotion), fixture);
    g_signal_connect(fixture->target, "button-release-event", G_CALLBACK(onRelease), fixture);
}

static void teardown(Fixture* fixture, gconstpointer) {
    gdk_event_free(fixture->source);
    gtk_widget_destroy(fixture->window);
}

static void motion(Fixture* fixture, gconstpointer) {
    fixture->expected_x = 42;
    fixture->expected_y = 17;
    bitsdojo_window::emitMouseMoveEvent(fixture->target, fixture->source, 42, 17);
    fixture->expected_x = -1;
    fixture->expected_y = -1;
    bitsdojo_window::emitMouseMoveEvent(fixture->target, fixture->source, -1, -1);
    g_assert_cmpint(fixture->motions, ==, 2);
}

static void release(Fixture* fixture, gconstpointer) {
    GdkEventButton pressed = {};
    pressed.x = 12;
    pressed.y = 13;
    pressed.button = 1;
    bitsdojo_window::emitMouseReleaseEvent(fixture->target, fixture->source, &pressed);
    g_assert_cmpint(fixture->releases, ==, 1);
}

static void missingSource(Fixture* fixture, gconstpointer) {
    bitsdojo_window::emitMouseMoveEvent(fixture->target, nullptr, 42, 17);
    g_assert_cmpint(fixture->motions, ==, 0);
    GtkWidget* unrealized = gtk_event_box_new();
    g_object_ref_sink(unrealized);
    bitsdojo_window::emitMouseMoveEvent(unrealized, fixture->source, 42, 17);
    g_object_unref(unrealized);

}

int main(int argc, char** argv) {
    gtk_test_init(&argc, &argv, nullptr);
    g_test_add("/pointer/motion", Fixture, nullptr, setup, motion, teardown);
    g_test_add("/pointer/drag-release", Fixture, nullptr, setup, release, teardown);
    g_test_add("/pointer/missing-source", Fixture, nullptr, setup, missingSource, teardown);
    return g_test_run();
}
