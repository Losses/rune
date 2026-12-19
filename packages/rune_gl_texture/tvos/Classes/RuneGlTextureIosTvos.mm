// tvOS has the EAGL and CoreVideo APIs the iOS renderer is written against,
// so it is compiled from the iOS source, found through the podspec's header
// search path, instead of being copied.
#include "RuneGlTextureIos.mm"
