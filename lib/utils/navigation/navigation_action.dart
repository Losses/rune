import 'package:fluent_ui/fluent_ui.dart';

import '../../utils/router/history.dart';
import '../../utils/router/navigation.dart';
import '../../providers/router_path.dart';

import 'navigation_intent.dart';

class NavigationAction extends Action<NavigationIntent> {
  NavigationAction();

  @override
  void invoke(covariant NavigationIntent intent) {
    if (!$hasLibraryNavigator ||
        $history.hasPendingModal ||
        $history.hasModal) {
      return;
    }

    // A flyout on top of the stack prevents $popTo from reusing a page.
    $closeContextMenus();
    final currentPath = $router.path;
    if (intent.path == currentPath) {
      return;
    }

    if ($history.containsPage(intent.path) && $popTo(intent.path)) {
      return;
    }

    $push(intent.path);
  }
}
