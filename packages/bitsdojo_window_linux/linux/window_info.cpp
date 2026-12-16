#include <glib.h>
#include "./window_info.h"

namespace bitsdojo_window {

GHashTable* windows_table = nullptr;

static void destroyWindowInfo(gpointer data) {
    delete static_cast<WindowInfo*>(data);
}

static void onWindowDestroy(GtkWidget* widget, gpointer /*user_data*/) {
    if (nullptr != windows_table) {
        g_hash_table_remove(windows_table, widget);
    }
}

WindowInfo* getWindowInfo(GtkWindow* window) {
    if (nullptr == windows_table) {
        windows_table = g_hash_table_new_full(g_direct_hash, g_direct_equal,
                                              nullptr, destroyWindowInfo);
    }
    WindowInfo* windowInfo;
    windowInfo = reinterpret_cast<WindowInfo*>(
        g_hash_table_lookup(windows_table, window));
    if (nullptr != windowInfo) {
        return windowInfo;
    }

    windowInfo = new WindowInfo();
    windowInfo->minWidth = -1;
    windowInfo->minHeight = -1;
    windowInfo->maxWidth = -1;
    windowInfo->maxHeight = -1;
    windowInfo->gripSize = 6;
    g_hash_table_insert(windows_table, window, windowInfo);
    if (nullptr != window) {
        g_signal_connect(G_OBJECT(window), "destroy",
                         G_CALLBACK(onWindowDestroy), nullptr);
    }
    return windowInfo;
}

}  // namespace bitsdojo_window