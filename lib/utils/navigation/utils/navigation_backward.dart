import '../../../providers/router_path.dart';
import '../../../utils/router/navigation.dart';
import '../../../config/navigation_query.dart';

/// Whether [path] is a page at the top of the library, such as the library
/// itself and the settings: one of the pages the navigation bar leads to
/// first.
bool isTopLevelPath(String? path) =>
    navigationQuery.getParent(path, false)?.path == '/';

bool navigationBackward() {
  final canPop = $pop();

  if (!canPop) {
    final path = $router.path;
    if (path == '/cover_wall' || path == '/lyrics') {
      $replace('/library');
      return true;
    }
    final parent = navigationQuery.getParent(path, false);
    if (parent != null && parent.path != '/' && parent.path != '/home') {
      $replace(parent.path);
      return true;
    }
    if (parent?.path == '/' && path != '/library') {
      $replace('/library');
      return true;
    }
  }

  return canPop;
}

/// Goes back, to the library when there is nowhere else to go back to.
/// Returns false when the library was already shown, so nothing changed.
bool navigateBackwardWithPop() {
  if (navigationBackward()) return true;
  if ($router.path == '/library') return false;
  $replace('/library');
  return true;
}
