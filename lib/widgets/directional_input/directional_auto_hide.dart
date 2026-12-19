import 'dart:async';

import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';

import '../../utils/platform.dart';

import 'directional_focus.dart';
import 'directional_slider.dart';

/// How long the controls over a view that fills the screen stay once no key
/// is pressed any more.
const directionalAutoHideDelay = Duration(seconds: 5);

const _fade = Duration(milliseconds: 200);

final _directionKeys = <LogicalKeyboardKey>{
  LogicalKeyboardKey.arrowUp,
  LogicalKeyboardKey.arrowDown,
  LogicalKeyboardKey.arrowLeft,
  LogicalKeyboardKey.arrowRight,
};

/// Hides the controls of the main shell over a view that fills the screen, on
/// a device driven by a remote. It is around the shell, and each control that
/// hides is in a [DirectionalAutoHide] below it. On other devices it is
/// [child] itself.
///
/// While [active], the view is entered with its controls hidden:
///
/// * Hidden: nothing that can be seen has the focus. Select or a direction
///   shows the controls, and moves the focus to the playback controls once
///   the key is let go, so that a key that is held activates nothing. Back is
///   left to the app, which leaves the view.
/// * Shown before the key was let go: when the app leaves the foreground the
///   controls hide again, and another key that is pressed moves the focus to
///   them at once without doing anything else, so that a release that never
///   arrives does not leave them shown with nothing focused.
/// * Shown: the keys are those of the controls. [hide] hides them again, which
///   is what Back does first. They also hide after [idleDelay] without a key
///   press, unless a slider is being adjusted or a menu or dialog is open.
///
/// When the view is left with its controls hidden, the focus returns to the
/// control of the shell it had before the view was entered.
class DirectionalAutoHideScope extends StatefulWidget {
  const DirectionalAutoHideScope({
    super.key,
    required this.active,
    required this.child,
    this.idleDelay = directionalAutoHideDelay,
  });

  /// Whether the view whose controls hide is shown.
  final bool active;

  /// The shell.
  final Widget child;

  /// How long the controls stay without a key press.
  final Duration idleDelay;

  static final _isActive = ValueNotifier<bool>(false);
  static final _isShown = ValueNotifier<bool>(true);
  static _DirectionalAutoHideScopeState? _current;

  /// Whether a view whose controls hide is shown. Its listeners are below the
  /// scope.
  static ValueListenable<bool> get isActive => _isActive;

  /// Whether the controls are shown, which they always are while no view
  /// hides them. Its listeners are below the scope.
  static ValueListenable<bool> get isShown => _isShown;

  /// Hides the controls that are shown over the view. Returns false when
  /// there was nothing to hide, and Back then leaves the view.
  static bool hide() => _current?._hideIfShown() ?? false;

  @override
  State<DirectionalAutoHideScope> createState() =>
      _DirectionalAutoHideScopeState();
}

class _DirectionalAutoHideScopeState extends State<DirectionalAutoHideScope>
    with WidgetsBindingObserver {
  /// Holds the focus while the controls are hidden, so that no control that
  /// cannot be seen has it. It shows nothing itself.
  final _holder = FocusNode(
    debugLabel: 'DirectionalAutoHide',
    canRequestFocus: false,
  );

  /// Whether the device is driven by a remote, as it was when this was first
  /// built.
  bool _attached = false;

  Timer? _idle;

  /// The control of the shell that had the focus last while no view hid the
  /// controls.
  FocusNode? _lastOutside;

  /// The control the focus returns to when the view is left.
  FocusNode? _entry;

  /// The key whose press moved the focus to the controls while it was still
  /// held. The rest of that press is kept from the control that got the focus.
  LogicalKeyboardKey? _spentKey;

  bool get _on => _attached && widget.active;

  bool get _shown => DirectionalAutoHideScope._isShown.value;

  @override
  void initState() {
    super.initState();
    if (!usesDirectionalInput) return;
    _attached = true;
    DirectionalAutoHideScope._current = this;
    WidgetsBinding.instance.addObserver(this);
    FocusManager.instance.addListener(_focusChanged);
    FocusManager.instance.addEarlyKeyEventHandler(_spentKeyEvent);
    HardwareKeyboard.instance.addHandler(_noteKey);
    _noteOutside(FocusManager.instance.primaryFocus);
    if (widget.active) _enter();
  }

  @override
  void didUpdateWidget(DirectionalAutoHideScope oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (!_attached || widget.active == oldWidget.active) return;
    if (widget.active) {
      _enter();
    } else {
      _leave();
    }
  }

  @override
  void dispose() {
    _idle?.cancel();
    if (_attached) {
      WidgetsBinding.instance.removeObserver(this);
      FocusManager.instance.removeListener(_focusChanged);
      FocusManager.instance.removeEarlyKeyEventHandler(_spentKeyEvent);
      HardwareKeyboard.instance.removeHandler(_noteKey);
      if (identical(DirectionalAutoHideScope._current, this)) {
        DirectionalAutoHideScope._current = null;
        DirectionalAutoHideScope._isActive.value = false;
        DirectionalAutoHideScope._isShown.value = true;
      }
    }
    _holder.dispose();
    super.dispose();
  }

  @override
  void didChangeAppLifecycleState(AppLifecycleState state) {
    if (state == AppLifecycleState.resumed) return;
    // The release of a held key may never arrive.
    _spentKey = null;
    // The key that showed the controls was to give them the focus once it
    // was let go. Without that they would be shown with nothing focused.
    if (_on && _shown && _holder.hasPrimaryFocus) _hide();
  }

  void _enter() {
    _entry = _lastOutside;
    DirectionalAutoHideScope._isActive.value = true;
    _hide();
  }

  void _leave() {
    _idle?.cancel();
    _spentKey = null;
    final focus = FocusManager.instance.primaryFocus;
    // A control of the bars that is shown and focused is where the user is:
    // one of them was pressed to leave.
    final stays =
        _shown &&
        _isControl(focus) &&
        switch (shellRegionOf(focus!)) {
          ShellRegion.navigation || ShellRegion.playback => true,
          _ => false,
        };
    final entry = _entry;
    _entry = null;
    DirectionalAutoHideScope._isActive.value = false;
    DirectionalAutoHideScope._isShown.value = true;
    // The controls can take the focus again once this frame is built.
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (!mounted || widget.active) return;
      if (!stays &&
          entry != null &&
          entry.context != null &&
          entry.canRequestFocus &&
          scopeShownOver(entry) == null) {
        focusWithoutKeyboard(entry);
      }
      _holder.canRequestFocus = false;
    });
  }

  static bool _isControl(FocusNode? node) =>
      node != null && node is! FocusScopeNode && node.context != null;

  void _noteOutside(FocusNode? focus) {
    if (_on || !_isControl(focus)) return;
    if (shellRegionOf(focus!) != null) _lastOutside = focus;
  }

  void _focusChanged() {
    final focus = FocusManager.instance.primaryFocus;
    _noteOutside(focus);
    if (!_on) return;
    if (_shown) {
      _arm();
      return;
    }
    // A page that appears under the hidden controls is given the focus by its
    // navigator. A menu or a dialog is not under the holder, and keeps it.
    if (focus != null &&
        !identical(focus, _holder) &&
        focus.ancestors.contains(_holder)) {
      _holder.requestFocus();
    }
  }

  /// Every key that is pressed while the controls are shown keeps them, also
  /// one a control takes for itself.
  bool _noteKey(KeyEvent event) {
    if (_on && _shown && event is! KeyUpEvent) _arm();
    return false;
  }

  void _arm() {
    _idle?.cancel();
    _idle = Timer(widget.idleDelay, _idled);
  }

  void _idled() {
    if (!mounted || !_on || !_shown) return;
    if (_isBusy()) {
      _arm();
      return;
    }
    _hide();
  }

  /// Whether the user is in the middle of something the controls are needed
  /// for: a value that is being chosen, or a menu or dialog that is open.
  bool _isBusy() {
    if (DirectionalSlider.isAdjusting) return true;
    final focus = FocusManager.instance.primaryFocus;
    if (focus == null || identical(focus, _holder)) return false;
    return !focus.ancestors.contains(_holder);
  }

  bool _hideIfShown() {
    if (!_on || !_shown) return false;
    _hide();
    return true;
  }

  void _hide() {
    _idle?.cancel();
    DirectionalAutoHideScope._isShown.value = false;
    _holder.canRequestFocus = true;
    _holder.requestFocus();
  }

  void _show() {
    if (_shown) return;
    DirectionalAutoHideScope._isShown.value = true;
    _arm();
  }

  /// Moves the focus from the holder to the playback controls, or to the
  /// navigation bar when there are none. Returns whether it moved.
  bool _focusControls() {
    if (!mounted || !_on || !_shown || !_holder.hasPrimaryFocus) return false;
    if (!focusShellRegion(ShellRegion.playback) &&
        !focusShellRegion(ShellRegion.navigation)) {
      return false;
    }
    _holder.canRequestFocus = false;
    return true;
  }

  /// Does what [_focusControls] does once the frame that shows the controls
  /// is built.
  void _focusControlsAfterFrame() {
    WidgetsBinding.instance.addPostFrameCallback((_) => _focusControls());
    WidgetsBinding.instance.ensureVisualUpdate();
  }

  /// Takes the repeats and the release of [_spentKey] before the control
  /// that has the focus by now gets them: a Select that is still held would
  /// activate it.
  KeyEventResult _spentKeyEvent(KeyEvent event) {
    if (event.logicalKey != _spentKey) return KeyEventResult.ignored;
    // A new press of the key, whose release was lost.
    if (event is KeyDownEvent) {
      _spentKey = null;
      return KeyEventResult.ignored;
    }
    if (event is KeyUpEvent) _spentKey = null;
    return KeyEventResult.handled;
  }

  KeyEventResult _key(FocusNode node, KeyEvent event) {
    if (!_on || !_holder.hasPrimaryFocus) return KeyEventResult.ignored;
    final key = event.logicalKey;
    if (!_directionKeys.contains(key) && !directionalSelectKeys.contains(key)) {
      return KeyEventResult.ignored;
    }
    if (event is KeyDownEvent) {
      // The controls are already shown when the key that showed them was
      // never let go, as far as the app was told. They are laid out, so this
      // press gives them the focus now, and nothing more.
      if (_shown && _focusControls()) _spentKey = key;
      _show();
    } else if (event is KeyUpEvent && _shown) {
      // A key that is still held would repeat on the control that gets the
      // focus, and a held Select would activate it.
      _focusControlsAfterFrame();
    }
    return KeyEventResult.handled;
  }

  @override
  Widget build(BuildContext context) {
    if (!_attached) return widget.child;
    return Focus(
      focusNode: _holder,
      includeSemantics: false,
      onKeyEvent: _key,
      child: widget.child,
    );
  }
}

/// A control, or a group of them, that a [DirectionalAutoHideScope] hides:
/// while hidden it is not drawn, takes no focus and is not hit by a pointer.
/// On a device without a remote it is [child] itself.
class DirectionalAutoHide extends StatelessWidget {
  const DirectionalAutoHide({super.key, required this.child});

  /// What hides.
  final Widget child;

  @override
  Widget build(BuildContext context) {
    if (!usesDirectionalInput) return child;
    return ValueListenableBuilder<bool>(
      valueListenable: DirectionalAutoHideScope.isShown,
      builder: (context, shown, child) => IgnorePointer(
        ignoring: !shown,
        child: ExcludeFocus(
          excluding: !shown,
          child: AnimatedOpacity(
            opacity: shown ? 1 : 0,
            duration: _fade,
            child: child,
          ),
        ),
      ),
      child: child,
    );
  }
}
