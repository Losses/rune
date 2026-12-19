// tvOS registers the iOS plugin class, compiled from the iOS source, found
// through the podspec's header search path, instead of being copied.
#ifdef RUNE_GL_TVOS_PROBES
#import "RuneTvosProbe.h"
#endif

// Clang checks nullability completeness in headers only, and takes the iOS
// source for one once it is included: it is an implementation, annotated the
// way one is.
#pragma clang diagnostic push
#pragma clang diagnostic ignored "-Wnullability-completeness"
#include "RuneGlTexturePlugin.mm"
#pragma clang diagnostic pop
