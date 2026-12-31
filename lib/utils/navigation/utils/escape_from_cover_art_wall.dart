import '../../../providers/router_path.dart';

import '../../router/history.dart';
import '../../router/navigation.dart';
import '../../router/route_entry.dart';

bool escapeFromCoverArtWall() {
  if (!$hasLibraryNavigator ||
      $history.hasModal ||
      $history.current is! RouteEntry ||
      $router.path != '/cover_wall') {
    return false;
  }

  while ($hasLibraryNavigator &&
      !$history.hasModal &&
      $history.current is RouteEntry &&
      $router.path == '/cover_wall') {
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
