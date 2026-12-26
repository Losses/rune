import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter/rendering.dart';

import '../../../utils/gradient.dart';

/// Default bleed in logical pixels around a [ViewportGradientMaskItem] so
/// outer text shadows (`blurRadius: 10.0`) and `ImageFilter.blur` halos are
/// included in the fade mask without clipping.
const double kViewportGradientMaskBleed = 32.0;

/// Fades its child out to nothing over [percentage] of its height at each end,
/// by a mask that eases rather than ramps straight.
class GradientMask extends StatefulWidget {
  final Widget child;
  final double percentage;

  const GradientMask({
    super.key,
    required this.child,
    this.percentage = 30,
  }) : assert(percentage >= 0 && percentage <= 50);

  @override
  State<GradientMask> createState() => _GradientMaskState();
}

class _GradientMaskState extends State<GradientMask> {
  Rect? _cachedBounds;
  Shader? _cachedShader;
  double? _cachedPercentage;

  @override
  void didUpdateWidget(GradientMask oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.percentage != widget.percentage) {
      _cachedBounds = null;
      _cachedShader = null;
      _cachedPercentage = null;
    }
  }

  Shader _getShader(Rect bounds) {
    final cachedShader = _cachedShader;
    if (cachedShader != null &&
        _cachedBounds == bounds &&
        _cachedPercentage == widget.percentage) {
      return cachedShader;
    }
    final shader = fadeThroughGradient(
      Colors.white,
      solidBegin: widget.percentage / 100,
      solidEnd: (100 - widget.percentage) / 100,
    ).createShader(bounds);
    _cachedBounds = bounds;
    _cachedShader = shader;
    _cachedPercentage = widget.percentage;
    return shader;
  }

  @override
  Widget build(BuildContext context) {
    return ShaderMask(
      shaderCallback: _getShader,
      blendMode: BlendMode.dstIn,
      child: widget.child,
    );
  }
}

/// Provides the viewport geometry reference, fade [percentage], and scroll
/// notification source for descendant [ViewportGradientMaskItem] widgets.
class ViewportGradientMaskScope extends InheritedWidget {
  final GlobalKey viewportKey;
  final double percentage;
  final double bleed;
  final Listenable? scrollListenable;

  const ViewportGradientMaskScope({
    super.key,
    required this.viewportKey,
    this.percentage = 30,
    this.bleed = kViewportGradientMaskBleed,
    this.scrollListenable,
    required super.child,
  }) : assert(percentage >= 0 && percentage <= 50),
       assert(bleed >= 0);

  static ViewportGradientMaskScope? maybeOf(BuildContext context) {
    return context
        .dependOnInheritedWidgetOfExactType<ViewportGradientMaskScope>();
  }

  static ViewportGradientMaskScope of(BuildContext context) {
    final scope = maybeOf(context);
    assert(
      scope != null,
      'ViewportGradientMaskItem must be used inside a ViewportGradientMaskScope.',
    );
    return scope!;
  }

  @override
  bool updateShouldNotify(ViewportGradientMaskScope oldWidget) {
    return viewportKey != oldWidget.viewportKey ||
        percentage != oldWidget.percentage ||
        bleed != oldWidget.bleed ||
        scrollListenable != oldWidget.scrollListenable;
  }
}

/// Applies the enclosing [ViewportGradientMaskScope]'s viewport-aligned
/// `fadeThroughGradient` `BlendMode.dstIn` mask **only** when this item (plus
/// [ViewportGradientMaskScope.bleed]) intersects the top or bottom fade band.
///
/// Items strictly inside the solid middle band paint directly with zero
/// `ShaderMaskLayer` and zero offscreen `saveLayer`.
class ViewportGradientMaskItem extends SingleChildRenderObjectWidget {
  const ViewportGradientMaskItem({
    super.key,
    required super.child,
  });

  @override
  RenderObject createRenderObject(BuildContext context) {
    final scope = ViewportGradientMaskScope.of(context);
    return _RenderViewportGradientMaskItem(
      viewportKey: scope.viewportKey,
      percentage: scope.percentage,
      bleed: scope.bleed,
      scrollListenable: scope.scrollListenable,
    );
  }

  @override
  void updateRenderObject(
    BuildContext context,
    RenderObject renderObject,
  ) {
    final scope = ViewportGradientMaskScope.of(context);
    (renderObject as _RenderViewportGradientMaskItem)
      ..viewportKey = scope.viewportKey
      ..percentage = scope.percentage
      ..bleed = scope.bleed
      ..scrollListenable = scope.scrollListenable;
  }
}

class _ViewportGeometry {
  final double left;
  final double top;
  final double bottom;
  final double viewportWidth;
  final double viewportHeight;

  const _ViewportGeometry({
    required this.left,
    required this.top,
    required this.bottom,
    required this.viewportWidth,
    required this.viewportHeight,
  });
}

class _RenderViewportGradientMaskItem extends RenderProxyBox {
  _RenderViewportGradientMaskItem({
    required GlobalKey viewportKey,
    required double percentage,
    required double bleed,
    required Listenable? scrollListenable,
  }) : _viewportKey = viewportKey,
       _percentage = percentage,
       _bleed = bleed,
       _scrollListenable = scrollListenable;

  GlobalKey _viewportKey;
  GlobalKey get viewportKey => _viewportKey;
  set viewportKey(GlobalKey value) {
    if (_viewportKey == value) return;
    _viewportKey = value;
    _invalidateShader();
    markNeedsPaint();
  }

  double _percentage;
  double get percentage => _percentage;
  set percentage(double value) {
    if (_percentage == value) return;
    _percentage = value;
    _invalidateShader();
    _syncMaskState(forceRepaintIfMasked: true);
  }

  double _bleed;
  double get bleed => _bleed;
  set bleed(double value) {
    if (_bleed == value) return;
    _bleed = value;
    _syncMaskState(forceRepaintIfMasked: true);
  }

  Listenable? _scrollListenable;
  Listenable? get scrollListenable => _scrollListenable;
  set scrollListenable(Listenable? value) {
    if (identical(_scrollListenable, value)) return;
    if (attached) {
      _scrollListenable?.removeListener(_handleScroll);
    }
    _scrollListenable = value;
    if (attached) {
      _scrollListenable?.addListener(_handleScroll);
    }
  }

  bool _needsMask = false;
  double? _lastLeft;
  double? _lastTop;
  double? _lastBottom;
  double? _lastViewportWidth;
  double? _lastViewportHeight;

  Rect? _cachedShaderBounds;
  double? _cachedShaderPercentage;
  Shader? _cachedShader;

  void _invalidateShader() {
    _cachedShaderBounds = null;
    _cachedShaderPercentage = null;
    _cachedShader = null;
  }

  @override
  bool get alwaysNeedsCompositing => child != null && _needsMask;

  @override
  void attach(PipelineOwner owner) {
    super.attach(owner);
    _scrollListenable?.addListener(_handleScroll);
  }

  @override
  void detach() {
    _scrollListenable?.removeListener(_handleScroll);
    super.detach();
  }

  @override
  void dispose() {
    _scrollListenable?.removeListener(_handleScroll);
    _cachedShader = null;
    layer = null;
    super.dispose();
  }

  void _handleScroll() {
    if (!attached) return;
    // Scroll notifications can fire before the viewport commits the new
    // child layout offsets (e.g. during ScrollController.jumpTo), so mark
    // for paint and evaluate the exact post-layout geometry in paint().
    // During steady-state playback (not scrolling) this listener never fires.
    markNeedsPaint();
  }

  _ViewportGeometry? _computeViewportGeometry() {
    if (!attached || !hasSize) return null;
    if (owner?.debugDoingLayout == true) return null;
    final viewportRenderObject = _viewportKey.currentContext?.findRenderObject();
    if (viewportRenderObject is! RenderBox ||
        !viewportRenderObject.attached ||
        !viewportRenderObject.hasSize) {
      return null;
    }
    final viewportSize = viewportRenderObject.size;
    if (viewportSize.width <= 0 || viewportSize.height <= 0) {
      return null;
    }

    final Offset originInViewport;
    try {
      originInViewport = localToGlobal(
        Offset.zero,
        ancestor: viewportRenderObject,
      );
    } catch (_) {
      return null;
    }

    if (!originInViewport.dx.isFinite || !originInViewport.dy.isFinite) {
      return null;
    }

    return _ViewportGeometry(
      left: originInViewport.dx,
      top: originInViewport.dy,
      bottom: originInViewport.dy + size.height,
      viewportWidth: viewportSize.width,
      viewportHeight: viewportSize.height,
    );
  }

  bool _isOutsideViewport(_ViewportGeometry geometry) {
    return geometry.bottom + _bleed <= 0 ||
        geometry.top - _bleed >= geometry.viewportHeight;
  }

  bool _intersectsFadeBand(_ViewportGeometry geometry) {
    if (_isOutsideViewport(geometry)) return false;
    final solidTop = geometry.viewportHeight * (_percentage / 100.0);
    final solidBottom =
        geometry.viewportHeight * ((100.0 - _percentage) / 100.0);
    return geometry.top < solidTop + _bleed ||
        geometry.bottom > solidBottom - _bleed;
  }

  void _applyGeometryChange(
    _ViewportGeometry geometry, {
    bool forceRepaintIfMasked = false,
  }) {
    final newNeedsMask = _intersectsFadeBand(geometry);
    final wasMasked = _needsMask;
    final positionChanged =
        _lastLeft != geometry.left ||
        _lastTop != geometry.top ||
        _lastBottom != geometry.bottom ||
        _lastViewportWidth != geometry.viewportWidth ||
        _lastViewportHeight != geometry.viewportHeight;

    _lastLeft = geometry.left;
    _lastTop = geometry.top;
    _lastBottom = geometry.bottom;
    _lastViewportWidth = geometry.viewportWidth;
    _lastViewportHeight = geometry.viewportHeight;

    if (newNeedsMask != wasMasked) {
      _needsMask = newNeedsMask;
      markNeedsCompositingBitsUpdate();
      markNeedsPaint();
    } else if (newNeedsMask && (positionChanged || forceRepaintIfMasked)) {
      markNeedsPaint();
    }
  }

  void _syncMaskState({bool forceRepaintIfMasked = false}) {
    final geometry = _computeViewportGeometry();
    if (geometry == null) {
      markNeedsPaint();
      return;
    }
    _applyGeometryChange(geometry, forceRepaintIfMasked: forceRepaintIfMasked);
  }

  Shader _getOrCreateShader(Rect shaderBounds) {
    final cached = _cachedShader;
    if (cached != null &&
        _cachedShaderBounds == shaderBounds &&
        _cachedShaderPercentage == _percentage) {
      return cached;
    }
    final shader = fadeThroughGradient(
      Colors.white,
      solidBegin: _percentage / 100.0,
      solidEnd: (100.0 - _percentage) / 100.0,
    ).createShader(shaderBounds);
    _cachedShaderBounds = shaderBounds;
    _cachedShaderPercentage = _percentage;
    _cachedShader = shader;
    return shader;
  }

  @override
  void paint(PaintingContext context, Offset offset) {
    final child = this.child;
    if (child == null) {
      layer = null;
      return;
    }

    final geometry = _computeViewportGeometry();
    if (geometry == null) {
      layer = null;
      context.paintChild(child, offset);
      return;
    }

    final needsMask = _intersectsFadeBand(geometry);
    _lastLeft = geometry.left;
    _lastTop = geometry.top;
    _lastBottom = geometry.bottom;
    _lastViewportWidth = geometry.viewportWidth;
    _lastViewportHeight = geometry.viewportHeight;

    if (!needsMask) {
      _needsMask = false;
      layer = null;
      context.paintChild(child, offset);
      return;
    }

    // Clamp the inflated mask rect to the visible viewport bounds so offscreen
    // ShaderMaskLayer surfaces are minimal while keeping shader coordinates
    // aligned to the viewport origin.
    final clampedLeft = (geometry.left - _bleed).clamp(
      0.0,
      geometry.viewportWidth,
    );
    final clampedTop = (geometry.top - _bleed).clamp(
      0.0,
      geometry.viewportHeight,
    );
    final clampedRight = (geometry.left + size.width + _bleed).clamp(
      0.0,
      geometry.viewportWidth,
    );
    final clampedBottom = (geometry.top + size.height + _bleed).clamp(
      0.0,
      geometry.viewportHeight,
    );

    if (clampedRight <= clampedLeft || clampedBottom <= clampedTop) {
      _needsMask = false;
      layer = null;
      context.paintChild(child, offset);
      return;
    }

    _needsMask = true;
    final dx = offset.dx - geometry.left;
    final dy = offset.dy - geometry.top;
    final maskRect = Rect.fromLTRB(
      dx + clampedLeft,
      dy + clampedTop,
      dx + clampedRight,
      dy + clampedBottom,
    );
    // ShaderMaskLayer evaluates its shader relative to maskRect.topLeft.
    final shaderBounds = Rect.fromLTWH(
      -clampedLeft,
      -clampedTop,
      geometry.viewportWidth,
      geometry.viewportHeight,
    );
    final shader = _getOrCreateShader(shaderBounds);

    final existingLayer = layer;
    final maskLayer = existingLayer is ShaderMaskLayer
        ? existingLayer
        : ShaderMaskLayer();
    maskLayer
      ..shader = shader
      ..maskRect = maskRect
      ..blendMode = BlendMode.dstIn;
    layer = maskLayer;
    context.pushLayer(maskLayer, super.paint, offset);
  }
}
