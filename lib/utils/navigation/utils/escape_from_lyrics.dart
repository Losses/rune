import '../../../providers/router_path.dart';

import '../../router/history.dart';
import '../../router/navigation.dart';
import '../../router/route_entry.dart';

bool escapeFromLyrics() {
  if (!$hasLibraryNavigator ||
      $history.hasModal ||
      $history.current is! RouteEntry ||
      $router.path != '/lyrics') {
    return false;
  }

  while ($hasLibraryNavigator &&
      !$history.hasModal &&
      $history.current is RouteEntry &&
      $router.path == '/lyrics') {
    final lengthBefore = $history.history.length;
    if (!$pop()) {
      $replace('/library');
      break;
    }
    if ($history.history.length >= lengthBefore) {
      break;
    }
  }

  return true;
}
