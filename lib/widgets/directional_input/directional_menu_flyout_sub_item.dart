import 'package:flutter/services.dart';
import 'package:fluent_ui/fluent_ui.dart';

import '../../utils/platform.dart';

import 'directional_focus.dart';

/// A [MenuFlyoutSubItem] whose sub-menu has its first item focused when it
/// opens on a device driven by a remote, where the focus is the only way into
/// it. On other devices it is a plain [MenuFlyoutSubItem].
class DirectionalMenuFlyoutSubItem extends MenuFlyoutSubItem {
  DirectionalMenuFlyoutSubItem({
    super.key,
    super.leading,
    required super.text,
    super.trailing,
    required MenuItemsBuilder items,
    super.showBehavior,
    super.showHoverDelay,
  }) : super(
         items: usesDirectionalInput
             ? (context) => [
                 MenuFlyoutItemBuilder(
                   builder: (context) => const _FocusFirstMenuItem(),
                 ),
                 ...items(context),
               ]
             : items,
       );
}

/// Takes no room in a menu, and moves the focus to the menu's first item when
/// the menu appears.
class _FocusFirstMenuItem extends StatefulWidget {
  const _FocusFirstMenuItem();

  @override
  State<_FocusFirstMenuItem> createState() => _FocusFirstMenuItemState();
}

class _FocusFirstMenuItemState extends State<_FocusFirstMenuItem> {
  /// A menu builds its items a second time once it knows its own width, which
  /// replaces their focus nodes and drops the focus one of them had. The menu
  /// is watched for this many frames, and the focus is given again only when
  /// that took it away.
  static const _framesToWatch = 3;

  /// Whether a key was pressed since the menu opened. The focus is the user's
  /// from then on.
  bool _keyPressed = false;

  @override
  void initState() {
    super.initState();
    HardwareKeyboard.instance.addHandler(_noteKey);
    _focusFirstAfterFrame(_framesToWatch);
  }

  @override
  void dispose() {
    HardwareKeyboard.instance.removeHandler(_noteKey);
    super.dispose();
  }

  bool _noteKey(KeyEvent event) {
    if (event is KeyDownEvent) _stopWatching();
    return false;
  }

  void _stopWatching() {
    _keyPressed = true;
    HardwareKeyboard.instance.removeHandler(_noteKey);
  }

  void _focusFirstAfterFrame(int framesLeft) {
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (!mounted || _keyPressed) return;
      Element? menu;
      context.visitAncestorElements((element) {
        if (element.widget is! MenuFlyout) return true;
        menu = element;
        return false;
      });
      final found = menu;
      if (found == null) return;
      if (!_isUnder(FocusManager.instance.primaryFocus?.context, found)) {
        firstFocusUnder(context, found)?.requestFocus();
      }
      if (framesLeft == 1) {
        _stopWatching();
        return;
      }
      WidgetsBinding.instance.ensureVisualUpdate();
      _focusFirstAfterFrame(framesLeft - 1);
    });
  }

  static bool _isUnder(BuildContext? context, Element ancestor) {
    if (context == null || !context.mounted) return false;
    var found = false;
    context.visitAncestorElements((element) {
      found = identical(element, ancestor);
      return !found;
    });
    return found;
  }

  @override
  Widget build(BuildContext context) => const SizedBox.shrink();
}
