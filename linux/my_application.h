#ifndef FLUTTER_MY_APPLICATION_H_
#define FLUTTER_MY_APPLICATION_H_

#include <gtk/gtk.h>

G_DECLARE_FINAL_TYPE(MyApplication, my_application, MY, APPLICATION,
                     GtkApplication)

/**
 * my_application_new:
 * @assistant_mode: whether this process is the isolated desktop assistant
 *   (`--assistant-window`): a non-unique application with a transparent,
 *   non-activating overlay window instead of the main Rune window.
 *
 * Creates a new Flutter-based application.
 *
 * Returns: a new #MyApplication.
 */
MyApplication* my_application_new(gboolean assistant_mode);

#endif  // FLUTTER_MY_APPLICATION_H_
