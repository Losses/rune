// tvOS registers the iOS plugin class, compiled from the iOS source, found
// through the podspec's header search path, instead of being copied.
#ifdef RUNE_GL_TVOS_PROBES
#import "RuneTvosProbe.h"
#endif

#include "RuneGlTexturePlugin.mm"
