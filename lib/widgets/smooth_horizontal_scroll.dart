import 'package:flutter/gestures.dart';
import 'package:fluent_ui/fluent_ui.dart';

import '../utils/lerp_controller.dart';
import 'ax_reveal/widgets/reveal_effect_context.dart';

class SmoothScrollController extends ScrollController {
  final TickerProvider vsync;
  late final LerpController _lerpController;

  SmoothScrollController({
    super.initialScrollOffset,
    super.keepScrollOffset,
    super.debugLabel,
    required this.vsync,
  }) {
    _lerpController = LerpController(
      initialValue: initialScrollOffset,
      // The list can be rebuilt while a scroll animates; with no list
      // attached, the animation just ends.
      getter: () => hasClients ? offset : _lerpController.value,
      setter: (value) {
        if (hasClients) jumpTo(value);
      },
      vsync: vsync,
    );
    addListener(_handleExternalScroll);
  }

  void _handleExternalScroll() {
    if (!_lerpController.isAnimating) {
      _lerpController.syncValue(offset);
    }
  }

  @override
  void attach(ScrollPosition position) {
    super.attach(position);
    // A list rebuilt while a scroll animated starts where it is, not at the
    // target that animation left behind.
    if (!_lerpController.isAnimating && position.hasPixels) {
      _lerpController.syncValue(position.pixels);
    }
  }

  void smoothScrollBy(double delta) {
    double targetOffset = (_lerpController.value + delta).clamp(
      0.0,
      position.maxScrollExtent,
    );
    _lerpController.lerp(targetOffset);
  }

  void scrollTo(double x) {
    _lerpController.lerp(x);
  }

  @override
  void dispose() {
    removeListener(_handleExternalScroll);
    _lerpController.dispose();
    super.dispose();
  }
}

class SmoothHorizontalScroll extends StatefulWidget {
  final Widget Function(BuildContext, ScrollController) builder;
  final SmoothScrollController? controller;

  const SmoothHorizontalScroll({
    super.key,
    required this.builder,
    this.controller,
  });

  @override
  SmoothHorizontalScrollState createState() => SmoothHorizontalScrollState();
}

class SmoothHorizontalScrollState extends State<SmoothHorizontalScroll>
    with SingleTickerProviderStateMixin {
  late final SmoothScrollController _scrollController;
  RevealEffectContextState? _revealEffect;
  bool _isInternalController = false;
  bool _isRevealListenerAttached = false;

  @override
  void initState() {
    super.initState();
    _scrollController =
        widget.controller ?? SmoothScrollController(vsync: this);
    _isInternalController = widget.controller == null;
  }

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    _revealEffect = RevealEffectContext.maybeOf(context);

    if (_revealEffect != null && !_isRevealListenerAttached) {
      _scrollController.addListener(_refreshReveal);
      _isRevealListenerAttached = true;
    } else if (_revealEffect == null && _isRevealListenerAttached) {
      _scrollController.removeListener(_refreshReveal);
      _isRevealListenerAttached = false;
    }
  }

  void _refreshReveal() {
    _revealEffect?.forceRefresh();
  }

  @override
  void dispose() {
    if (_isRevealListenerAttached) {
      _scrollController.removeListener(_refreshReveal);
      _isRevealListenerAttached = false;
    }

    if (_isInternalController) {
      _scrollController.dispose();
    }

    super.dispose();
  }

  void _handlePointerSignal(PointerSignalEvent signal) {
    if (signal is PointerScrollEvent) {
      double scrollDelta =
          signal.scrollDelta.dx.abs() > signal.scrollDelta.dy.abs()
              ? signal.scrollDelta.dx
              : signal.scrollDelta.dy;

      _scrollController.smoothScrollBy(scrollDelta);
    }
  }

  @override
  Widget build(BuildContext context) {
    return Listener(
      onPointerSignal: _handlePointerSignal,
      child: widget.builder(context, _scrollController),
    );
  }
}
