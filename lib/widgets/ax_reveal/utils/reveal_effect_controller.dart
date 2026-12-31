import 'dart:math';

import 'package:fluent_ui/fluent_ui.dart';

import '../widgets/reveal_effect_context.dart';

import 'reveal_config.dart';
import 'animation_unit.dart';

class RevealEffectController extends ChangeNotifier {
  RevealConfig config;
  late final AnimationUnit _animationUnit;
  RevealEffectContextState _effectContext;
  final GlobalKey _widgetKey = GlobalKey();
  Offset? _localPosition;
  ScrollableState? _cachedScrollable;
  bool _scrollableResolved = false;

  AnimationUnit get animationUnit => _animationUnit;
  bool get mouseReleased => _animationUnit.mouseReleased;
  double get mouseDownAnimateLogicFrame =>
      _animationUnit.mouseDownAnimateLogicFrame;
  Offset? get localPosition => _localPosition;

  RevealEffectController(BuildContext context, this.config)
    : _effectContext = RevealEffectContext.of(context) {
    _animationUnit = AnimationUnit(controller: this);
    _effectContext.addUnit(_animationUnit);
  }

  void updateContext(RevealEffectContextState context) {
    if (identical(_effectContext, context)) return;
    _effectContext.removeUnit(_animationUnit);
    _effectContext = context;
    _effectContext.addUnit(_animationUnit);
    if (_animationUnit.mousePressed || _animationUnit.mouseReleased) {
      _effectContext.startAnimation(_animationUnit);
    }
    _effectContext.forceRefresh();
  }

  void updateScrollable(ScrollableState? scrollable) {
    _cachedScrollable = scrollable;
    _scrollableResolved = true;
  }

  void updateMousePosition(
    Offset? position, {
    Map<RenderBox, (Offset, Size)>? viewportCache,
  }) {
    final previousPosition = _localPosition;
    if (position == null && previousPosition == null) return;
    final context = _widgetKey.currentContext;
    if (position != null && context != null) {
      final renderObject = context.findRenderObject();
      if (renderObject is! RenderBox ||
          !renderObject.attached ||
          !renderObject.hasSize ||
          renderObject.size.isEmpty) {
        _localPosition = null;
      } else {
        final w = renderObject.size.width;
        final h = renderObject.size.height;
        final s = renderObject.size.shortestSide;

        final hR = renderObject.size.longestSide * config.hoverLightFillRadius;
        final bR = s * config.borderFillRadius;

        final r = max(hR, bR);

        if (_isOutsideScrollableViewport(
          context,
          position,
          r,
          viewportCache,
        )) {
          _localPosition = null;
        } else {
          final Offset localPosition = renderObject.globalToLocal(position);

          // Check if the point is within the widget's bounds expanded by r.
          if (localPosition.dx >= 0 - r &&
              localPosition.dy >= 0 - r &&
              localPosition.dx <= w + r &&
              localPosition.dy <= h + r) {
            _localPosition = localPosition;
          } else {
            _localPosition = null;
          }
        }
      }
    } else {
      _localPosition = null;
    }

    if (_localPosition != previousPosition) notify();
  }

  bool _isOutsideScrollableViewport(
    BuildContext context,
    Offset globalPosition,
    double radius,
    Map<RenderBox, (Offset, Size)>? viewportCache,
  ) {
    final ScrollableState? scrollable;
    if (_scrollableResolved) {
      final cached = _cachedScrollable;
      if (cached == null) {
        scrollable = null;
      } else if (cached.mounted) {
        scrollable = cached;
      } else {
        scrollable = Scrollable.maybeOf(context);
        _cachedScrollable = scrollable;
      }
    } else {
      scrollable = Scrollable.maybeOf(context);
      _cachedScrollable = scrollable;
      _scrollableResolved = true;
    }
    if (scrollable == null) return false;
    final viewportObject = scrollable.context.findRenderObject();
    if (viewportObject is! RenderBox ||
        !viewportObject.attached ||
        !viewportObject.hasSize ||
        viewportObject.size.isEmpty) {
      return false;
    }
    final (vpLocal, vpSize) = viewportCache != null
        ? viewportCache.putIfAbsent(
            viewportObject,
            () => (
              viewportObject.globalToLocal(globalPosition),
              viewportObject.size,
            ),
          )
        : (viewportObject.globalToLocal(globalPosition), viewportObject.size);
    return vpLocal.dx < -radius ||
        vpLocal.dy < -radius ||
        vpLocal.dx > vpSize.width + radius ||
        vpLocal.dy > vpSize.height + radius;
  }

  void mouseDown() {
    _animationUnit.mousePressed = true;
    _animationUnit.mouseReleased = false;
    _animationUnit.cleanedUpForAnimation = false;
    _animationUnit.mouseDownAnimateStartFrame = null;
    _animationUnit.mouseDownAnimateReleasedFrame = null;
    _animationUnit.mouseDownAnimateLogicFrame = 0.0;
    _animationUnit.mouseDownAnimateCurrentFrame = _effectContext.currentFrame;
    _effectContext.startAnimation(_animationUnit);
  }

  void mouseUp() {
    _animationUnit.mousePressed = false;
    _animationUnit.mouseReleased = true;
    _animationUnit.mouseDownAnimateReleasedFrame = _effectContext.currentFrame;
  }

  void cancelPress() {
    final wasActive =
        _animationUnit.mousePressed ||
        _animationUnit.mouseDownAnimateLogicFrame > 0;
    _animationUnit.mousePressed = false;
    _effectContext.stopAnimation(_animationUnit);
    if (wasActive) {
      notify();
    }
  }

  void mouseExit() {
    updateMousePosition(null);
  }

  @override
  dispose() {
    _cachedScrollable = null;
    _scrollableResolved = false;
    super.dispose();
    _effectContext.removeUnit(_animationUnit);
  }

  notify() {
    _animationUnit.currentFrame = _effectContext.currentFrame;
    if (hasListeners) {
      notifyListeners();
    }
  }

  GlobalKey get widgetKey => _widgetKey;
}
