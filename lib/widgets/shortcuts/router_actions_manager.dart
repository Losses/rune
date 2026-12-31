import 'package:flutter/foundation.dart' show defaultTargetPlatform, kIsWeb;
import 'package:flutter/services.dart';
import 'package:fluent_ui/fluent_ui.dart';

import '../../utils/navigation/back_action.dart';
import '../../utils/navigation/back_intent.dart';
import '../../utils/navigation/escape_action.dart';
import '../../utils/navigation/escape_intent.dart';
import '../../utils/navigation/navigation_action.dart';
import '../../utils/navigation/navigation_intent.dart';
import '../../utils/navigation/controller_action.dart';
import '../../utils/navigation/controller_intent.dart';
import '../../utils/navigation/open_action.dart';
import '../../utils/navigation/open_intent.dart';
import '../../utils/navigation/utils/navigation_backward.dart';

import '../navigation_mouse_key_listener.dart';

/// Routes keyboard and native menu commands to the app's navigation actions.
class NavigationShortcutManager extends StatefulWidget {
  const NavigationShortcutManager(this.child, {super.key});
  // Method channel for Android back button
  static const MethodChannel popChannel = MethodChannel('ci.not.rune/pop');

  final Widget child;

  @override
  State<NavigationShortcutManager> createState() =>
      _NavigationShortcutManagerState();
}

class _NavigationShortcutManagerState extends State<NavigationShortcutManager> {
  static const _menuChannel = MethodChannel('ci.not.rune/menu');
  // A replacement may register its handlers before the old state is disposed.
  static _NavigationShortcutManagerState? _handlerOwner;

  final _navigation = NavigationAction();
  final _usesNativeMenu =
      !kIsWeb && defaultTargetPlatform == TargetPlatform.macOS;

  @override
  void initState() {
    super.initState();
    _handlerOwner = this;
    if (_usesNativeMenu) {
      _menuChannel.setMethodCallHandler((call) async {
        if (call.method != 'showSettings') throw MissingPluginException();
        _navigation.invoke(const NavigationIntent('/settings'));
      });
    }
    NavigationShortcutManager.popChannel.setMethodCallHandler((call) async {
      // Handle back button press on Android
      if (call.method == 'pop') {
        return navigationBackward();
      }
    });
  }

  @override
  void dispose() {
    if (identical(_handlerOwner, this)) {
      _handlerOwner = null;
      if (_usesNativeMenu) {
        _menuChannel.setMethodCallHandler(null);
      }
      NavigationShortcutManager.popChannel.setMethodCallHandler(null);
    }
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    return Actions(
      actions: <Type, Action<Intent>>{
        NavigationIntent: _navigation,
        ControllerIntent: ControllerAction(context),
        EscapeIntent: EscapeAction(),
        BackIntent: BackAction(),
        OpenIntent: OpenAction(),
      },
      child: NavigationMouseKeyListener(
        onBackwardMouseButtonTapDown: (_) {
          navigationBackward();
        },
        child: widget.child,
      ),
    );
  }
}
