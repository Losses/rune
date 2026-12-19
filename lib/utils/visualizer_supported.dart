import 'dart:io';

import 'platform.dart';

/// Whether the platform has the texture bridge to the Rust visualizer.
bool get isVisualizerSupported {
  // tvOS reports itself as iOS, and the bridge is not built for it.
  if (isTvOS) return false;
  return Platform.isMacOS ||
      Platform.isIOS ||
      Platform.isWindows ||
      Platform.isLinux ||
      Platform.isAndroid;
}
