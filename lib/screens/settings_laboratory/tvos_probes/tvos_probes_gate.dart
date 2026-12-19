import 'package:flutter/foundation.dart';

import '../../../utils/platform.dart';

/// The route of the tvOS visualizer probe page.
const tvosProbesRoute = '/settings/tvos_probes';

/// Whether this build carries the tvOS visualizer feasibility probes: a debug
/// build for Apple TV made with `--dart-define=RUNE_TVOS_PROBES=true`.
///
/// The probes drive debug-only native code, so every entry to them, the route
/// included, is behind this.
bool get tvosProbesEnabled =>
    kDebugMode && isTvOS && const bool.fromEnvironment('RUNE_TVOS_PROBES');
