import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter/foundation.dart';

import '../../providers/router_path.dart';
import '../../utils/navigation/back_action.dart';
import '../../utils/navigation/utils/navigation_backward.dart';
import '../../utils/platform.dart';
import '../shortcuts/router_actions_manager.dart';

/// Takes the system's Back for the open library in place of popping its page
/// off the app's navigator: the gesture and button of a phone, and the Back of
/// a remote that no key handler took, such as one pressed on a text field.
class LibraryBackScope extends StatelessWidget {
  const LibraryBackScope({super.key, required this.child});

  /// What the open library shows.
  final Widget child;

  @override
  Widget build(BuildContext context) {
    return PopScope(
      canPop: false,
      onPopInvokedWithResult: (didPop, _) async {
        if (didPop) return;
        if (usesDirectionalInput) {
          // At the top level the page's route passes Back on to the system,
          // and it does not get here.
          goBackInLibrary();
          return;
        }
        final previousPath = $router.path;
        final handled = navigationBackward();
        if (!handled &&
            $router.path == previousPath &&
            !kIsWeb &&
            defaultTargetPlatform == TargetPlatform.android) {
          await NavigationShortcutManager.popChannel.invokeMethod<void>(
            'moveTaskToBack',
          );
        }
      },
      child: child,
    );
  }
}
