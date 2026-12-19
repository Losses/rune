#ifndef RUNE_TVOS_PROBE_H_
#define RUNE_TVOS_PROBE_H_

#ifdef RUNE_GL_TVOS_PROBES

#import <Flutter/Flutter.h>

NS_ASSUME_NONNULL_BEGIN

// Debug-only support for the tvOS visualizer feasibility probes: a generated
// test texture, the hub symbol lookup report and the renderer input feed, on a
// method channel of its own.
@interface RuneTvosProbe : NSObject

+ (void)registerWithRegistrar:(id<FlutterPluginRegistrar>)registrar;

@end

NS_ASSUME_NONNULL_END

#endif  // RUNE_GL_TVOS_PROBES

#endif  // RUNE_TVOS_PROBE_H_
