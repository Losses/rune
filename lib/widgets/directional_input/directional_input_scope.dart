import 'package:flutter/services.dart';
import 'package:fluent_ui/fluent_ui.dart';

import '../../utils/platform.dart';

import 'directional_focus.dart';
import 'directional_slider.dart';

/// Makes focus behave as a device driven by a remote expects, for everything
/// below it. It does nothing on other devices.
///
/// * One control is focused at all times. A dialog, a menu or a page that
///   appears gets its first control focused, and when the focused control goes
///   away or gives the focus up, the focus returns to a control of the same
///   scope.
/// * A text field is focused like any other control: every direction moves the
///   focus away from it, and it is edited only after Select is pressed on it.
///   While it is edited, a direction moves its caret, and leaves the field
///   when the caret has nowhere to go that way.
/// * The focused control is always drawn as focused, and Play/Pause plays or
///   pauses whatever is on screen while the app is in the foreground.
/// * A slider that is being adjusted gives its value up when Play/Pause is
///   taken and when the app leaves the foreground.
///
/// Whether the device is driven by a remote is read once, when this is first
/// built.
class DirectionalInputScope extends StatefulWidget {
  const DirectionalInputScope({
    super.key,
    required this.child,
    this.onPlayPause,
  });

  /// The app.
  final Widget child;

  /// Called when Play/Pause is pressed, wherever the focus is, while the app
  /// is in the foreground. Returns whether it played or paused anything: the
  /// key is reported as not handled when it did not, as with nothing to
  /// play.
  ///
  /// The platform sends the same key for its own command to play or pause,
  /// which also comes from outside the app and while it is in the background.
  /// The player answers that command itself, so the key is left alone then.
  final bool Function(BuildContext context)? onPlayPause;

  /// How many times the controls were searched for one to focus.
  @visibleForTesting
  static int debugFocusSearches = 0;

  @override
  State<DirectionalInputScope> createState() => _DirectionalInputScopeState();
}

/// The control a scope had focused last, and where it was on the screen.
class _Remembered {
  _Remembered(this.node, this.rect);

  final FocusNode node;
  final Rect rect;
}

/// A press of Select on a text field, which starts the editing once the key
/// is let go.
typedef _PendingEdit = ({LogicalKeyboardKey key, EditableTextState field});

class _DirectionalInputScopeState extends State<DirectionalInputScope>
    with WidgetsBindingObserver {
  static const _shortcuts = <ShortcutActivator, Intent>{
    SingleActivator(LogicalKeyboardKey.arrowUp): _LeaveTextFieldIntent(
      TraversalDirection.up,
    ),
    SingleActivator(LogicalKeyboardKey.arrowDown): _LeaveTextFieldIntent(
      TraversalDirection.down,
    ),
    SingleActivator(LogicalKeyboardKey.arrowLeft): _LeaveTextFieldIntent(
      TraversalDirection.left,
    ),
    SingleActivator(LogicalKeyboardKey.arrowRight): _LeaveTextFieldIntent(
      TraversalDirection.right,
    ),
  };

  late final _actions = <Type, Action<Intent>>{
    _LeaveTextFieldIntent: _LeaveTextFieldAction(
      isEdited: (field) => identical(field, _editing),
    ),
    DirectionalFocusIntent: _DirectionalFocusAction(),
  };

  /// The control each scope had focused last, to return to when the scope has
  /// the focus again without a control of its own: a page under a menu that
  /// closes, a menu under a dialog that closes. A scope that is gone takes its
  /// entry with it.
  final _remembered = Expando<_Remembered>('remembered focus');

  _PendingEdit? _pendingEdit;

  /// The text field the keyboard was brought up for, until the focus changes
  /// or the app leaves the foreground. Its arrow keys move the caret.
  ///
  /// Nothing tells when the keyboard is closed while the field keeps the
  /// focus, as after an action the field does not give the focus up for, so
  /// this can outlive the editing.
  EditableTextState? _editing;

  /// Whether the press of Play/Pause that is held was taken. Its repeats and
  /// its release are reported as the press was.
  bool _playPauseTaken = false;

  bool _restoreScheduled = false;

  /// The controls that could take the focus when none of them was one to give
  /// it to. While they are the same there is nothing to look for again.
  List<FocusNode>? _nothingToFocusAmong;

  /// How the focused control was drawn before this took over, and null when
  /// it never did. [dispose] undoes what [initState] did, whatever the device
  /// is said to be by then.
  FocusHighlightStrategy? _highlightBefore;

  bool get _attached => _highlightBefore != null;

  @override
  void initState() {
    super.initState();
    if (!usesDirectionalInput) return;
    _highlightBefore = FocusManager.instance.highlightStrategy;
    WidgetsBinding.instance.addObserver(this);
    FocusManager.instance.addListener(_focusChanged);
    FocusManager.instance.addEarlyKeyEventHandler(_playPauseKey);
    // The platform counts as a touch device, where the focused control is
    // drawn as focused only after a key was pressed, and no longer once the
    // remote's touch surface is used.
    FocusManager.instance.highlightStrategy =
        FocusHighlightStrategy.alwaysTraditional;
    _focusChanged();
  }

  @override
  void dispose() {
    final highlightBefore = _highlightBefore;
    if (highlightBefore != null) {
      WidgetsBinding.instance.removeObserver(this);
      FocusManager.instance.removeListener(_focusChanged);
      FocusManager.instance.removeEarlyKeyEventHandler(_playPauseKey);
      FocusManager.instance.highlightStrategy = highlightBefore;
      forgetCrossingUnlessAt(null);
    }
    _pendingEdit = null;
    _editing = null;
    super.dispose();
  }

  @override
  void didChangeAppLifecycleState(AppLifecycleState state) {
    if (state == AppLifecycleState.resumed) return;
    // The release of a held key may never arrive, and the keyboard is gone
    // when the app comes back.
    _pendingEdit = null;
    _editing = null;
    _playPauseTaken = false;
    // What plays can change while the app is away, and the focus stays where
    // it was.
    DirectionalSlider.cancelAdjusting();
  }

  /// Play/Pause belongs to the music wherever the focus is, also in a dialog
  /// or a menu, where the shortcuts of the app are off.
  KeyEventResult _playPauseKey(KeyEvent event) {
    if (event.logicalKey != LogicalKeyboardKey.mediaPlayPause) {
      return KeyEventResult.ignored;
    }
    final onPlayPause = widget.onPlayPause;
    if (onPlayPause == null) return KeyEventResult.ignored;
    // A state that was never reported is that of an app that has just been
    // opened.
    final state = WidgetsBinding.instance.lifecycleState;
    if (state != null && state != AppLifecycleState.resumed) {
      return KeyEventResult.ignored;
    }
    if (event is KeyDownEvent) {
      _playPauseTaken = onPlayPause(context);
      // The value a slider shows was chosen before the music changed.
      if (_playPauseTaken) DirectionalSlider.cancelAdjusting();
    }
    return _playPauseTaken ? KeyEventResult.handled : KeyEventResult.ignored;
  }

  static bool _isControl(FocusNode? node) =>
      node != null && node is! FocusScopeNode;

  void _focusChanged() {
    final focus = FocusManager.instance.primaryFocus;
    // The key that asked to edit a field is no longer held on that field, and
    // its release may never arrive.
    _pendingEdit = null;
    if (!identical(_editing?.widget.focusNode, focus)) _editing = null;
    if (_isControl(focus)) _remember(focus!);
    forgetCrossingUnlessAt(focus);
    _nothingToFocusAmong = null;
    WidgetsBinding.instance.ensureVisualUpdate();
    _scheduleRestore();
  }

  void _remember(FocusNode control) {
    final scope = control.enclosingScope;
    if (scope == null) return;
    final rect = focusRectOf(control) ?? _remembered[scope]?.rect ?? Rect.zero;
    _remembered[scope] = _Remembered(control, rect);
  }

  void _scheduleRestore() {
    if (_restoreScheduled) return;
    _restoreScheduled = true;
    // What the scope shows is built in the frame after the focus reaches it.
    WidgetsBinding.instance.addPostFrameCallback((_) {
      _restoreScheduled = false;
      if (mounted) _restore();
    });
  }

  void _restore() {
    final focus = FocusManager.instance.primaryFocus;
    final shownOver = focus == null ? null : scopeShownOver(focus);
    if (shownOver != null) {
      // Its own focused control takes the focus back, or the scope itself
      // until it has one.
      shownOver.requestFocus();
      final leaf = focusedLeaf();
      if (_isControl(leaf)) focusWithoutKeyboard(leaf);
      return;
    }
    if (_isControl(focus)) {
      // It is laid out by now, and may have been scrolled into view.
      _remember(focus!);
      return;
    }
    final leaf = focusedLeaf();
    if (leaf is! FocusScopeNode) {
      focusWithoutKeyboard(leaf);
      return;
    }
    // Nothing can be focused yet, for example while a dialog is loading. Each
    // frame that is drawn asks again, and the controls are searched only once
    // those that can take the focus have changed. A button that is no longer
    // disabled is the same control as before, and one more of those.
    final before = _nothingToFocusAmong;
    if (before != null && _areFocusableControls(before)) {
      _scheduleRestore();
      return;
    }
    DirectionalInputScope.debugFocusSearches += 1;
    // The innermost scope can be one that has nothing left to focus, such as
    // the scope of a part of a dialog that was replaced. A scope around it
    // then has the controls that are shown now.
    FocusNode? target;
    for (
      FocusScopeNode? scope = leaf;
      target == null && scope != null;
      scope = scope.enclosingScope
    ) {
      target = _targetIn(scope);
      // A scope around a dialog also has the page under it.
      if (target != null && scopeShownOver(target) != null) target = null;
    }
    if (target == null) {
      _nothingToFocusAmong = _focusableControls().toList();
      _scheduleRestore();
      return;
    }
    focusWithoutKeyboard(target);
  }

  /// The controls of the app that can take the focus, in the order the focus
  /// manager keeps them in.
  static Iterable<FocusNode> _focusableControls() =>
      FocusManager.instance.rootScope.traversalDescendants.where(_isControl);

  /// Whether [controls] are the ones that can take the focus now.
  static bool _areFocusableControls(List<FocusNode> controls) {
    var count = 0;
    for (final control in _focusableControls()) {
      if (count >= controls.length || !identical(controls[count], control)) {
        return false;
      }
      count += 1;
    }
    return count == controls.length;
  }

  /// The control [scope] gives the focus to: the one it had focused last, the
  /// one nearest to where that was when it is gone, such as a row that was
  /// deleted, and its first control when it never had one focused.
  FocusNode? _targetIn(FocusScopeNode scope) {
    final remembered = _remembered[scope];
    if (remembered == null) return initialFocusIn(scope);
    final last = remembered.node;
    // A node its owner keeps after its control is gone still names the scope
    // it was in, so the scope is asked.
    if (last.canRequestFocus && scope.descendants.contains(last)) return last;
    return nearestFocusIn(scope, remembered.rect) ?? initialFocusIn(scope);
  }

  /// Select on a text field starts editing it, which brings up the keyboard,
  /// and asks for the keyboard again on a field that is already edited, which
  /// may have lost it. Back ends the editing and leaves the focus on the
  /// field.
  KeyEventResult _textFieldKey(FocusNode node, KeyEvent event) {
    final field = _focusedTextField();
    if (field == null) return KeyEventResult.ignored;
    final key = event.logicalKey;
    final edited = identical(field, _editing);
    if (directionalBackKeys.contains(key)) {
      if (!edited) return KeyEventResult.ignored;
      if (event is KeyDownEvent) {
        _editing = null;
        // The scope gives the focus back to the field, without the keyboard.
        field.widget.focusNode.unfocus();
      }
      return KeyEventResult.handled;
    }
    if (!directionalSelectKeys.contains(key)) return KeyEventResult.ignored;
    if (event is KeyUpEvent) {
      final pending = _pendingEdit;
      if (pending == null || pending.key != key) return KeyEventResult.ignored;
      _pendingEdit = null;
      if (identical(pending.field, field)) {
        _editing = field;
        field.requestKeyboard();
      }
      return KeyEventResult.handled;
    }
    // The keyboard does not come up while the press that asks for it is still
    // held, so it is asked for when the key is let go. A held key repeats, and
    // asks once.
    if (event is KeyDownEvent) _pendingEdit = (key: key, field: field);
    return KeyEventResult.handled;
  }

  @override
  Widget build(BuildContext context) {
    if (!_attached) return widget.child;
    return Shortcuts(
      shortcuts: _shortcuts,
      child: Actions(
        actions: _actions,
        child: Focus(
          canRequestFocus: false,
          skipTraversal: true,
          includeSemantics: false,
          onKeyEvent: _textFieldKey,
          child: widget.child,
        ),
      ),
    );
  }
}

EditableTextState? _focusedTextField() => FocusManager
    .instance
    .primaryFocus
    ?.context
    ?.findAncestorStateOfType<EditableTextState>();

class _LeaveTextFieldIntent extends Intent {
  const _LeaveTextFieldIntent(this.direction);

  final TraversalDirection direction;
}

/// Whether the caret of [field] has somewhere to go in [direction].
bool _caretCanFollow(EditableTextState field, TraversalDirection direction) {
  final value = field.textEditingValue;
  final selection = value.selection;
  if (!selection.isValid) return false;
  final forward = switch (direction) {
    TraversalDirection.right => true,
    TraversalDirection.left => false,
    // A single line has no line above or below it.
    TraversalDirection.down when field.widget.maxLines != 1 => true,
    TraversalDirection.up when field.widget.maxLines != 1 => false,
    _ => null,
  };
  if (forward == null) return false;
  // The key first brings a range down to a caret.
  if (!selection.isCollapsed) return true;
  return forward
      ? selection.extentOffset < value.text.length
      : selection.extentOffset > 0;
}

/// Moves the focus out of a text field. It is disabled elsewhere, so that the
/// key goes on to the shortcuts above, and while the field is edited and its
/// caret can follow the direction, so that a keyboard's arrow keys move the
/// caret.
///
/// A caret that has nowhere to go lets the focus leave, so that a field which
/// is wrongly taken to be edited still holds nobody.
class _LeaveTextFieldAction extends Action<_LeaveTextFieldIntent> {
  _LeaveTextFieldAction({required this.isEdited});

  final bool Function(EditableTextState field) isEdited;

  @override
  bool isEnabled(_LeaveTextFieldIntent intent) {
    final field = _focusedTextField();
    if (field == null) return false;
    return !isEdited(field) || !_caretCanFollow(field, intent.direction);
  }

  @override
  void invoke(_LeaveTextFieldIntent intent) {
    moveFocusWithoutKeyboard(intent.direction);
  }
}

/// Moves the focus between controls as Flutter does, without starting to edit
/// a text field the focus lands on.
class _DirectionalFocusAction extends Action<DirectionalFocusIntent> {
  @override
  void invoke(DirectionalFocusIntent intent) {
    moveFocusWithoutKeyboard(intent.direction);
  }
}
