import 'dart:io';

import 'package:flutter/foundation.dart';

import 'platform.dart';

bool? _tvOSDefineOverride;

/// Stands in for the `RUNE_TVOS_VISUALIZER` define in a test, which sets it
/// back to null when it is done. A test cannot pass the define to one file
/// only.
@visibleForTesting
set debugTvOSVisualizerDefine(bool? value) => _tvOSDefineOverride = value;

/// Whether the platform has the texture bridge to the Rust visualizer.
///
/// The bridge is built for tvOS, where the visualizer is still experimental:
/// it is offered there only by a build made with
/// `--dart-define=RUNE_TVOS_VISUALIZER=true`.
bool get isVisualizerSupported {
  // tvOS reports itself as iOS.
  if (isTvOS) {
    return _tvOSDefineOverride ??
        const bool.fromEnvironment('RUNE_TVOS_VISUALIZER');
  }
  return Platform.isMacOS ||
      Platform.isIOS ||
      Platform.isWindows ||
      Platform.isLinux ||
      Platform.isAndroid;
}
