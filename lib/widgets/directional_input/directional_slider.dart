import 'package:flutter/services.dart';
import 'package:fluent_ui/fluent_ui.dart';

import '../../utils/platform.dart';

import 'directional_focus.dart';

/// Builds the slider a [DirectionalSlider] shows at [value].
typedef DirectionalSliderBuilder =
    Widget Function(BuildContext context, double value);

/// A slider for a device driven by a remote, where the directions that change
/// a slider's value are the ones that move the focus. On other devices it is
/// the slider [builder] builds, at [value].
///
/// With a remote it is one control around that slider, which itself takes no
/// focus and no keys, and it is in one of two states:
///
/// * Browsing: every direction moves the focus, and the value never changes.
/// * Adjusting, after Select: the directions along the slider change a value
///   that is only shown. Select hands it to [onCommit] once, unless it was
///   never changed. Back gives it up and keeps the focus here, and so does
///   losing the focus: one of the other two directions gives it up when it
///   has a control to move the focus to, and changes nothing otherwise.
///   [cancelAdjusting] gives it up as well, for what happens elsewhere.
class DirectionalSlider extends StatefulWidget {
  const DirectionalSlider({
    super.key,
    required this.value,
    this.min = 0,
    this.max = 100,
    required this.step,
    required this.onCommit,
    required this.builder,
    this.onPreview,
    this.vertical = false,
    this.resetKey,
    this.focusNode,
  });

  /// The value shown while browsing, and the one adjusting starts from. It
  /// can change while adjusting, as a playing position does, without changing
  /// the value that is shown then.
  final double value;

  /// The lowest value that can be chosen.
  final double min;

  /// The highest value that can be chosen.
  final double max;

  /// How far one press moves the value while adjusting.
  final double step;

  /// Takes the value that was chosen, also when it is the one adjusting
  /// started from: [value] may have moved on since. The slider cannot be
  /// focused when null.
  final ValueChanged<double>? onCommit;

  /// Builds the slider that is shown, at the value it is given.
  final DirectionalSliderBuilder builder;

  /// Told the value shown while adjusting, and null when that ends, for what
  /// is shown beside the slider.
  ///
  /// When adjusting ends because this widget is rebuilt or removed, the null
  /// arrives after that frame, when the owner may itself be gone: a [State]
  /// checks that it is still mounted before it calls `setState`.
  final ValueChanged<double?>? onPreview;

  /// Whether the slider runs from the bottom up. Up and down then change the
  /// value, and left and right leave it.
  final bool vertical;

  /// What the value belongs to, such as the playing track. Adjusting is given
  /// up when it changes.
  final Object? resetKey;

  /// The node of the control, for an owner that moves the focus to it. One is
  /// made when null.
  final FocusNode? focusNode;

  /// Gives up the value of the slider that is being adjusted, if there is
  /// one, and leaves the focus where it is. The next Select on that slider
  /// starts adjusting anew.
  ///
  /// It is for whatever makes the value that is shown out of date without
  /// the slider being told: a key that is taken before it reaches the
  /// slider, or the app leaving the foreground.
  static void cancelAdjusting() =>
      _DirectionalSliderState._adjusting?._show(null);

  /// Whether a slider is being adjusted. What would take the slider away
  /// meanwhile, such as controls that hide when nothing is pressed, waits for
  /// the value to be confirmed or given up.
  static bool get isAdjusting => _DirectionalSliderState._adjusting != null;

  @override
  State<DirectionalSlider> createState() => _DirectionalSliderState();
}

class _DirectionalSliderState extends State<DirectionalSlider> {
  static final _directions = <LogicalKeyboardKey, TraversalDirection>{
    LogicalKeyboardKey.arrowUp: TraversalDirection.up,
    LogicalKeyboardKey.arrowDown: TraversalDirection.down,
    LogicalKeyboardKey.arrowLeft: TraversalDirection.left,
    LogicalKeyboardKey.arrowRight: TraversalDirection.right,
  };

  /// The slider that is being adjusted. Only the focused one can be.
  static _DirectionalSliderState? _adjusting;

  FocusNode? _ownNode;

  FocusNode get _node =>
      widget.focusNode ??
      (_ownNode ??= FocusNode(debugLabel: 'DirectionalSlider'));

  /// The value shown while adjusting, and null while browsing.
  double? _preview;

  /// Whether the value was changed since adjusting started. One that never
  /// was is not worth handing over.
  bool _changed = false;

  @override
  void didUpdateWidget(DirectionalSlider oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (_preview == null) return;
    if (widget.resetKey == oldWidget.resetKey && widget.onCommit != null) {
      return;
    }
    _setPreview(null);
    _reportEndAfterFrame();
  }

  @override
  void dispose() {
    if (_preview != null) {
      _setPreview(null);
      _reportEndAfterFrame();
    }
    _ownNode?.dispose();
    super.dispose();
  }

  void _setPreview(double? preview) {
    _preview = preview;
    if (preview != null) {
      _adjusting = this;
    } else if (identical(_adjusting, this)) {
      _adjusting = null;
    }
  }

  /// Tells the owner that adjusting is over once this frame is built: the
  /// owner is being built, or taken down, right now.
  void _reportEndAfterFrame() {
    final onPreview = widget.onPreview;
    if (onPreview == null) return;
    WidgetsBinding.instance.addPostFrameCallback((_) => onPreview(null));
  }

  void _show(double? preview) {
    if (preview == _preview) return;
    setState(() => _setPreview(preview));
    widget.onPreview?.call(preview);
  }

  void _focusChanged(bool focused) {
    if (!mounted) return;
    if (!focused) _show(null);
    // The border is drawn from the node, which a build does not listen to.
    setState(() {});
  }

  /// How far [direction] moves the value, or null when it leads away from the
  /// slider.
  double? _change(TraversalDirection direction) {
    final forward = Directionality.of(context) == TextDirection.ltr
        ? TraversalDirection.right
        : TraversalDirection.left;
    return switch (direction) {
      TraversalDirection.up => widget.vertical ? widget.step : null,
      TraversalDirection.down => widget.vertical ? -widget.step : null,
      _ when widget.vertical => null,
      _ => direction == forward ? widget.step : -widget.step,
    };
  }

  KeyEventResult _key(FocusNode node, KeyEvent event) {
    final key = event.logicalKey;
    final direction = _directions[key];
    final isSelect = directionalSelectKeys.contains(key);
    final preview = _preview;
    if (preview == null) {
      if (direction != null) {
        if (event is! KeyUpEvent) moveFocusWithoutKeyboard(direction);
        return KeyEventResult.handled;
      }
      if (!isSelect || widget.onCommit == null) return KeyEventResult.ignored;
      if (event is KeyDownEvent) {
        _changed = false;
        _show(widget.value);
      }
      return KeyEventResult.handled;
    }
    if (direction != null) {
      if (event is KeyUpEvent) return KeyEventResult.handled;
      final change = _change(direction);
      if (change == null) {
        // With nothing that way the focus stays, and so does the value: the
        // press was a slip of the thumb.
        if (moveFocusWithoutKeyboard(direction)) _show(null);
      } else {
        final next = (preview + change).clamp(widget.min, widget.max);
        if (next != preview) _changed = true;
        _show(next);
      }
      return KeyEventResult.handled;
    }
    if (isSelect) {
      if (event is KeyDownEvent) {
        _show(null);
        if (_changed) widget.onCommit?.call(preview);
      }
      return KeyEventResult.handled;
    }
    if (directionalBackKeys.contains(key)) {
      if (event is KeyDownEvent) _show(null);
      return KeyEventResult.handled;
    }
    return KeyEventResult.ignored;
  }

  @override
  Widget build(BuildContext context) {
    if (!usesDirectionalInput) return widget.builder(context, widget.value);
    final preview = _preview;
    final accent = FluentTheme.of(context).accentColor;
    return Focus(
      focusNode: _node,
      canRequestFocus: widget.onCommit != null,
      onFocusChange: _focusChanged,
      onKeyEvent: _key,
      child: FocusBorder(
        focused: _node.hasPrimaryFocus,
        // Filled while adjusting, to tell it from the slider that only has
        // the focus.
        child: DecoratedBox(
          decoration: BoxDecoration(
            color: preview == null ? null : accent.withValues(alpha: 0.3),
            borderRadius: BorderRadius.circular(4),
          ),
          child: ExcludeFocus(
            child: widget.builder(context, preview ?? widget.value),
          ),
        ),
      ),
    );
  }
}
