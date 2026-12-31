import 'dart:math' as math;

import 'package:flutter/gestures.dart';
import 'package:fluent_ui/fluent_ui.dart';

import '../utils/lerp_controller.dart';
import 'ax_reveal/widgets/reveal_effect_context.dart';

// Share the platform's drag threshold, momentum and in-range deceleration.
// Apply resistance only to the part of a gesture that goes past an edge.
class _PanoramaPhysics extends BouncingScrollPhysics {
  const _PanoramaPhysics({required super.decelerationRate, super.parent});

  @override
  _PanoramaPhysics applyTo(ScrollPhysics? ancestor) => _PanoramaPhysics(
    decelerationRate: decelerationRate,
    parent: buildParent(ancestor),
  );

  // A wide window can have just a few pixels of travel. A long pull should
  // still feel elastic without dragging an entire extra column into view.
  double _limit(ScrollMetrics p) => math.min(100.0, p.viewportDimension * .2);

  // A critically damped spring starting at the edge peaks at speed / (e * rate).
  // Scale its maximum throw down for small viewports, e.g. the band layout.
  static const _rate = 18.0;
  static const _transfer = BouncingScrollSimulation.maxSpringTransferVelocity;
  static const _spring = SpringDescription(
    mass: 1,
    stiffness: _rate * _rate,
    damping: 2 * _rate,
  );

  @override
  SpringDescription get spring => _spring;

  double _gain(double limit) =>
      math.min(frictionFactor(0), limit * math.e * _rate / _transfer);

  @override
  double applyPhysicsToUserOffset(ScrollMetrics position, double offset) {
    final edge = offset > 0
        ? position.minScrollExtent
        : position.maxScrollExtent;
    final distance = (position.pixels - edge) * offset.sign;
    if (offset.abs() <= distance) return offset;

    final travel = math.max(0.0, distance);
    final limit = _limit(position);
    final room = limit + math.min(0.0, distance);
    if (room <= 0) return offset.sign * travel;

    // Integrate the platform's quadratic resistance over the entire delta.
    // Splitting a pull into more pointer events gives the same displacement.
    final remaining = room / limit;
    final pull = (offset.abs() - travel) * _gain(limit) * remaining * remaining;
    return offset.sign * (travel + room * pull / (room + pull));
  }

  @override
  Simulation? createBallisticSimulation(
    ScrollMetrics position,
    double velocity,
  ) {
    final limit = _limit(position);
    final gain = _gain(limit);
    if (!position.outOfRange) {
      if (velocity == 0) return null;
      // Run both directions toward a trailing edge. Flutter caps positive
      // spring transfer velocity, but a negative fling can exceed that cap.
      final forward = velocity > 0
          ? position
          : position.copyWith(
              minScrollExtent: -position.maxScrollExtent,
              maxScrollExtent: -position.minScrollExtent,
              pixels: -position.pixels,
            );
      final glide = super.createBallisticSimulation(forward, velocity.abs());
      return glide == null
          ? null
          : _PanoramaFling(glide, forward.maxScrollExtent, velocity.sign, gain);
    }
    final edge = position.pixels.clamp(
      position.minScrollExtent,
      position.maxScrollExtent,
    );
    final stretch = position.pixels - edge;
    final remaining = limit > 0
        ? math.max(0.0, 1 - stretch.abs() / limit)
        : 0.0;
    // Release with the velocity of the stretched content. For a quick reversal,
    // keep the critically damped return on the original side of the edge.
    final outward = velocity * stretch.sign;
    final speed = outward > 0
        ? math.min(outward, _transfer) * gain * remaining * remaining
        : math.max(outward, -_rate * stretch.abs());
    return ScrollSpringSimulation(
      spring,
      position.pixels,
      edge,
      speed * stretch.sign,
      tolerance: toleranceFor(position),
    );
  }
}

// Preserve the platform glide in range. Crossing an edge during a fling
// should meet the same resistance as crossing it with a finger still down.
class _PanoramaFling extends Simulation {
  _PanoramaFling(this.glide, this.edge, this.direction, this.gain);

  final Simulation glide;
  final double edge, direction, gain;

  @override
  double x(double time) {
    final x = glide.x(time);
    return direction * (x > edge ? edge + (x - edge) * gain : x);
  }

  @override
  double dx(double time) =>
      direction * glide.dx(time) * (glide.x(time) > edge ? gain : 1);

  @override
  bool isDone(double time) => glide.isDone(time);
}

// SingleChildScrollView corrects its offset on every layout. An artwork or
// hover update can otherwise snap a stretched strip to its edge mid-gesture.
class _SettlingScrollPosition extends ScrollPositionWithSingleContext {
  _SettlingScrollPosition({
    required super.physics,
    required super.context,
    required super.initialPixels,
    required super.keepScrollOffset,
    required super.oldPosition,
    required super.debugLabel,
    required this.settleOverscroll,
    this.hasFixedExtent = false,
  });

  final bool settleOverscroll;
  final bool hasFixedExtent;

  ScrollActivity? get currentActivity => activity;

  @override
  void absorb(ScrollPosition other) {
    super.absorb(other);
    if (settleOverscroll && hasContentDimensions && outOfRange) {
      correctPixels(pixels.clamp(minScrollExtent, maxScrollExtent));
      goIdle();
    }
  }
}

class _PanoramaPosition extends _SettlingScrollPosition {
  _PanoramaPosition({
    required super.physics,
    required super.context,
    required super.initialPixels,
    required super.keepScrollOffset,
    required super.oldPosition,
    required super.debugLabel,
    required super.settleOverscroll,
    super.hasFixedExtent = true,
  });

  @override
  void correctBy(double correction) {
    if (hasContentDimensions &&
        outOfRange &&
        (isScrollingNotifier.value || activity is HoldScrollActivity) &&
        correction == pixels.clamp(minScrollExtent, maxScrollExtent) - pixels) {
      return;
    }
    super.correctBy(correction);
  }
}

/// Scrolls a panorama with native horizontal input and a smooth wheel fallback.
class SmoothScrollController extends ScrollController {
  final TickerProvider vsync;
  late final LerpController _lerpController;
  bool _applyingStep = false;
  bool _reduceMotion = false;
  bool _reprobeExtentOnce = false;
  double? _recoveryTarget;
  ScrollActivity? _recoveryActivity;
  int _recoveryGeneration = 0;

  SmoothScrollController({
    super.initialScrollOffset,
    super.keepScrollOffset,
    super.debugLabel,
    required this.vsync,
  }) {
    _lerpController = LerpController(
      initialValue: initialScrollOffset,
      getter: () => offset,
      setter: _applyStep,
      vsync: vsync,
    );
    addListener(_handleExternalScroll);
  }

  @override
  ScrollPosition createScrollPosition(
    ScrollPhysics physics,
    ScrollContext context,
    ScrollPosition? oldPosition,
  ) {
    // Listen through the Scrollable so a change replaces its physics and
    // stops the old ticker on detach, including on clamping platforms.
    final host = context.storageContext;
    _reduceMotion =
        MediaQuery.maybeDisableAnimationsOf(host) == true ||
        MediaQuery.maybeAccessibleNavigationOf(host) == true;
    final isSingleChild =
        host.findAncestorWidgetOfExactType<SingleChildScrollView>()?.controller ==
        this;
    if (axisDirectionToAxis(context.axisDirection) == Axis.horizontal &&
        physics is BouncingScrollPhysics) {
      if (_reduceMotion) {
        physics = ClampingScrollPhysics(parent: physics.parent);
      } else {
        physics = _PanoramaPhysics(
          decelerationRate: physics.decelerationRate,
          parent: physics.parent,
        );
      }
      // Lazy lists must still apply sliver offset corrections.
      if (isSingleChild) {
        return _PanoramaPosition(
          physics: physics,
          context: context,
          initialPixels: initialScrollOffset,
          keepScrollOffset: keepScrollOffset,
          oldPosition: oldPosition,
          debugLabel: debugLabel,
          settleOverscroll: _reduceMotion,
          hasFixedExtent: isSingleChild,
        );
      }
      if (_reduceMotion && oldPosition != null) {
        return _SettlingScrollPosition(
          physics: physics,
          context: context,
          initialPixels: initialScrollOffset,
          keepScrollOffset: keepScrollOffset,
          oldPosition: oldPosition,
          debugLabel: debugLabel,
          settleOverscroll: true,
          hasFixedExtent: isSingleChild,
        );
      }
    }
    return _SettlingScrollPosition(
      physics: physics,
      context: context,
      initialPixels: initialScrollOffset,
      keepScrollOffset: keepScrollOffset,
      oldPosition: oldPosition,
      debugLabel: debugLabel,
      settleOverscroll: false,
      hasFixedExtent: isSingleChild,
    );
  }

  bool get _hasFixedExtent {
    final current = position;
    return current is _SettlingScrollPosition && current.hasFixedExtent;
  }

  ScrollActivity? get _currentActivity {
    if (!hasClients) return null;
    final current = position;
    return current is _SettlingScrollPosition ? current.currentActivity : null;
  }

  @override
  void detach(ScrollPosition position) {
    _cancelGlide();
    super.detach(position);
  }

  void _handleExternalScroll() {
    // Native pointer scrolls, focus traversal and keyboard navigation can
    // update the position directly, without calling the controller.
    if (_applyingStep) return;
    if (_recoveryActivity != null &&
        identical(_currentActivity, _recoveryActivity)) {
      return;
    }
    _cancelGlide();
  }

  void _cancelGlide() {
    _lerpController.stop();
    _reprobeExtentOnce = false;
    _recoveryTarget = null;
    _recoveryActivity = null;
    _recoveryGeneration++;
  }

  double _bound(double value) =>
      value.clamp(position.minScrollExtent, position.maxScrollExtent);

  double _clampWheelTarget(double value) {
    if (_hasFixedExtent) return _bound(value);
    return value < position.minScrollExtent ? position.minScrollExtent : value;
  }

  void _applyStep(double value) {
    // A newly started keyboard/focus animation may own the position before
    // its first update has had a chance to notify the controller.
    if (position.isScrollingNotifier.value) {
      _cancelGlide();
      return;
    }
    // A lazy list estimates its end from the groups it has already built.
    // Reaching that estimate can lay out a much wider group. Stop only
    // when another layout cannot move us any farther.
    final next = _bound(_reduceMotion ? _lerpController.value : value);
    if (next == offset) {
      if (_reprobeExtentOnce) {
        _reprobeExtentOnce = false;
        return;
      }
      _cancelGlide();
      return;
    }
    _reprobeExtentOnce = false;
    if (_reduceMotion && next == _lerpController.value) _cancelGlide();
    _applyingStep = true;
    try {
      jumpTo(next);
    } finally {
      _applyingStep = false;
    }
  }

  /// Accumulate wheel ticks in the same direction, reversing immediately.
  void smoothScrollBy(double delta) {
    if (!hasClients || !position.hasContentDimensions || delta == 0) return;
    if (_recoveryTarget != null && !position.isScrollingNotifier.value) {
      _recoveryTarget = null;
    }
    if (_recoveryTarget case final target?) {
      final remaining = target - offset;
      final continuing = remaining * delta > 0;
      final from = continuing ? target : _bound(offset);
      scrollTo(_clampWheelTarget(from + delta));
      return;
    }
    final remaining = _lerpController.value - offset;
    final continuing = _lerpController.isAnimating && remaining * delta > 0;
    final from = continuing ? _lerpController.value : _bound(offset);
    scrollTo(_clampWheelTarget(from + delta));
  }

  /// Glide toward a destination which may be in a newly loaded group.
  void scrollTo(double x) {
    if (!hasClients || !position.hasContentDimensions) return;
    if (_reduceMotion) {
      _cancelGlide();
      final bounded = _bound(x);
      if (bounded == x) {
        position.jumpTo(x);
        return;
      }
      if (position.outOfRange || bounded != offset) {
        _applyingStep = true;
        try {
          position.jumpTo(bounded);
        } finally {
          _applyingStep = false;
        }
        _reprobeExtentOnce = true;
      }
      _lerpController.lerp(x);
      return;
    }
    // Jumping to an overscrolled offset restarts the spring, which would
    // cancel the first wheel tick. Let a driven scroll take over in place.
    if (position.outOfRange) {
      _cancelGlide();
      final target = _bound(x);
      final generation = ++_recoveryGeneration;
      _recoveryTarget = target;
      late final Future<void> recovery;
      _applyingStep = true;
      try {
        recovery = position.animateTo(
          target,
          duration: const Duration(milliseconds: 220),
          curve: Curves.easeOutCubic,
        );
        _recoveryActivity = _currentActivity;
      } finally {
        _applyingStep = false;
      }
      recovery.whenComplete(() {
        if (_recoveryGeneration != generation) return;
        _recoveryTarget = null;
        _recoveryActivity = null;
        if (hasClients &&
            position.hasContentDimensions &&
            x != target &&
            _bound(x) != offset) {
          _lerpController.lerp(x);
        }
      });
      return;
    }
    // End a previous native fling before the first wheel step is scheduled.
    if (position.isScrollingNotifier.value) position.jumpTo(offset);
    if (x == offset) {
      _cancelGlide();
    } else {
      _lerpController.lerp(x);
    }
  }

  @override
  void dispose() {
    removeListener(_handleExternalScroll);
    _lerpController.dispose();
    super.dispose();
  }
}

/// Lets the innermost scrollable consume a wheel signal first. Unclaimed
/// vertical ticks advance the horizontal strip under the pointer.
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
    if (signal is PointerScrollInertiaCancelEvent) {
      _scrollController._cancelGlide();
      return;
    }
    if (signal is! PointerScrollEvent || !_scrollController.hasClients) return;
    // Flutter already handles horizontal deltas (including Shift+wheel).
    // Never start a second animation for the same input.
    final delta = signal.scrollDelta;
    if (delta.dy.abs() <= delta.dx.abs()) return;
    final position = _scrollController.position;
    if (!position.hasContentDimensions) return;
    if (delta.dy > 0 ? position.extentAfter == 0 : position.extentBefore == 0) {
      _scrollController._cancelGlide();
      return;
    }
    GestureBinding.instance.pointerSignalResolver.register(signal, (_) {
      _scrollController.smoothScrollBy(delta.dy);
      signal.respond(allowPlatformDefault: false);
    });
  }

  @override
  Widget build(BuildContext context) {
    return Listener(
      onPointerDown: (_) => _scrollController._cancelGlide(),
      onPointerPanZoomStart: (_) => _scrollController._cancelGlide(),
      onPointerSignal: _handlePointerSignal,
      child: widget.builder(context, _scrollController),
    );
  }
}
