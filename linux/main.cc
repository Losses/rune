#include <signal.h>
#include <string.h>
#include <sys/prctl.h>
#include <unistd.h>

#include "my_application.h"

int main(int argc, char** argv) {
  gboolean assistant_mode = FALSE;
  for (int i = 1; i < argc; i++) {
    if (strcmp(argv[i], "--assistant-window") == 0) {
      assistant_mode = TRUE;
      break;
    }
  }
  if (assistant_mode) {
    // Ask the kernel to terminate the assistant child if the parent dies
    // unexpectedly (e.g. SIGKILL), even before the Dart isolate starts.
    const pid_t parent = getppid();
    prctl(PR_SET_PDEATHSIG, SIGTERM);
    if (getppid() != parent) {
      return 0;
    }
  }
  g_autoptr(MyApplication) app = my_application_new(assistant_mode);
  return g_application_run(G_APPLICATION(app), argc, argv);
}