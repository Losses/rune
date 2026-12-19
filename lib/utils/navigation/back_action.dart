import 'package:fluent_ui/fluent_ui.dart';

import '../../providers/router_path.dart';
import '../../widgets/directional_input/directional_focus.dart';
import '../platform.dart';
import '../router/history.dart';
import '../router/navigation.dart';
import 'utils/escape_from_current_view.dart';
import 'utils/escape_from_search.dart';
import 'utils/navigation_backward.dart';
import 'utils/escape_from_cover_art_wall.dart';

import 'back_intent.dart';

class BackAction extends Action<BackIntent> {
  BackAction();

  /// Returns whether there was anything to go back from.
  @override
  bool invoke(covariant BackIntent intent) {
    // Before a library is open there are no pages to go back through, only
    // what is open over the welcome screen.
    if (!$hasLibraryNavigator) return $pop();
    return goBackInLibrary();
  }

  /// With a remote, Back at the top level of the app belongs to the system,
  /// which leaves to the Home Screen. The key is reported as not handled there
  /// so that it gets it.
  @override
  KeyEventResult toKeyEventResult(BackIntent intent, bool invokeResult) {
    if (usesDirectionalInput && !invokeResult) return KeyEventResult.ignored;
    return super.toKeyEventResult(intent, invokeResult);
  }
}

/// Goes back from what the open library shows. Returns whether there was
/// anything to go back from.
///
/// With a remote, what is open over the page closes first, then the view
/// shown in place of a page, then the page. A page at the top of the library
/// has no page before it: Back moves the focus to the navigation bar, and
/// from there it is the system's, as [backBelongsToSystem] tells.
bool goBackInLibrary() {
  if (!usesDirectionalInput) {
    if (escapeFromSearch()) return true;
    if (escapeFromCoverArtWall()) return true;
    return navigateBackwardWithPop();
  }
  if ($history.isCurrentModal ||
      $history.isCurrentContextMenu ||
      $history.isCurrentLocalState) {
    return $pop();
  }
  if (escapeFromCurrentView()) return true;
  if (!isTopLevelPath($router.path)) return navigateBackwardWithPop();
  if (_focusIsInNavigationBar()) return false;
  return focusShellRegion(ShellRegion.navigation);
}

/// Whether Back is the system's to act on, which leaves to the Home Screen:
/// with a remote, on a page at the top of the library, once the focus is in
/// the navigation bar.
bool backBelongsToSystem() =>
    usesDirectionalInput &&
    $hasLibraryNavigator &&
    isTopLevelPath($router.path) &&
    _focusIsInNavigationBar();

bool _focusIsInNavigationBar() {
  final focus = FocusManager.instance.primaryFocus;
  return focus != null && shellRegionOf(focus) == ShellRegion.navigation;
}
