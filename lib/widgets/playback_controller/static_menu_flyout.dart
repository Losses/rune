import 'dart:async';
import 'dart:ui' as ui;

import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter/foundation.dart';
// ignore: deprecated_member_use
import 'package:flutter/material.dart' as m;
import 'package:flutter/rendering.dart';
import 'package:provider/provider.dart';

import '../../bindings/bindings.dart';
import '../../providers/router_path.dart';
import '../../providers/status.dart';
import '../router/rune_router_frame_implementation.dart';
import '../router/static_content_snapshot.dart';

/// Matches [FlyoutContent]'s default shape & hairline border exactly.
ShapeBorder _defaultFlyoutShape(FluentThemeData theme) => RoundedRectangleBorder(
  borderRadius: BorderRadius.circular(6.0),
  side: BorderSide(width: 0.25, color: theme.inactiveBackgroundColor),
);

/// Matches `fluent_ui` `Acrylic._inheritFontFamilies` so transparent [m.Material]
/// never switches font families relative to [MenuFlyout].
TextStyle _inheritFontFamilies(TextStyle style, TextStyle inherited) {
  return TextStyle(
    inherit: style.inherit,
    color: style.color,
    backgroundColor: style.backgroundColor,
    fontSize: style.fontSize,
    fontWeight: style.fontWeight,
    fontStyle: style.fontStyle,
    letterSpacing: style.letterSpacing,
    wordSpacing: style.wordSpacing,
    textBaseline: style.textBaseline,
    height: style.height,
    leadingDistribution: style.leadingDistribution,
    locale: style.locale,
    foreground: style.foreground,
    background: style.background,
    shadows: style.shadows,
    fontFeatures: style.fontFeatures,
    fontVariations: style.fontVariations,
    decoration: style.decoration,
    decorationColor: style.decorationColor,
    decorationStyle: style.decorationStyle,
    decorationThickness: style.decorationThickness,
    debugLabel: style.debugLabel,
    fontFamily: inherited.fontFamily,
    fontFamilyFallback: inherited.fontFamilyFallback,
    overflow: style.overflow,
  );
}

/// Exact replica of `fluent_ui`'s `_AcrylicPainter`.
class _AcrylicBackdropPainter extends CustomPainter {
  static final Color _red = const Color(0xFFFF0000).withValues(alpha: 0.12);
  static final Color _green = const Color(0xFF00FF00).withValues(alpha: 0.12);
  static final Color _blue = const Color(0xFF0000FF).withValues(alpha: 0.12);

  const _AcrylicBackdropPainter({
    required this.luminosityColor,
    required this.tintColor,
  });

  final Color luminosityColor;
  final Color tintColor;

  void paintOnCanvas(Canvas canvas) {
    canvas
      ..drawColor(luminosityColor, BlendMode.luminosity)
      ..drawColor(_red, BlendMode.saturation)
      ..drawColor(_green, BlendMode.saturation)
      ..drawColor(_blue, BlendMode.saturation)
      ..drawColor(
        tintColor,
        tintColor.a == 1.0 ? BlendMode.srcIn : BlendMode.color,
      );
  }

  @override
  void paint(Canvas canvas, Size size) => paintOnCanvas(canvas);

  @override
  bool shouldRepaint(_AcrylicBackdropPainter old) =>
      luminosityColor != old.luminosityColor || tintColor != old.tintColor;
}

class _MenuScrollBehavior extends FluentScrollBehavior {
  const _MenuScrollBehavior();

  @override
  TargetPlatform getPlatform(BuildContext context) => defaultTargetPlatform;

  @override
  ScrollPhysics getScrollPhysics(BuildContext context) =>
      const ClampingScrollPhysics();
}

/// A pixel-exact drop-in replacement for [MenuFlyout] that keeps a single
/// persistent interactive widget tree and swaps only its bottom acrylic
/// backdrop layer (`BackdropFilter` + `_AcrylicPainter`) to a pre-composited
/// native-resolution [ui.Image] after [settleDelay] idle while playing on an
/// eligible static route.
///
/// Because the menu content layer stays mounted across live <-> cached
/// transitions, `pointerDown`/`pointerUp` events are never dropped on first tap.
class StaticMenuFlyout extends StatelessWidget {
  const StaticMenuFlyout({
    super.key,
    this.items = const [],
    this.color,
    this.shape,
    this.shadowColor = Colors.black,
    this.elevation = 8.0,
    this.constraints,
    this.padding = const EdgeInsetsDirectional.only(top: 8.0),
    this.barrierColor,
    this.settleDelay = kStaticContentSnapshotSettleDelay,
    this.invalidationKey,
    this.mainContentKey,
    this.playbackControllerKey,
    this.pathOverride,
    this.onCacheStateChanged,
  });

  final List<MenuFlyoutItemBase> items;
  final Color? color;
  final ShapeBorder? shape;
  final Color shadowColor;
  final double elevation;
  final BoxConstraints? constraints;
  final EdgeInsetsGeometry? padding;

  /// Modal barrier color painted behind the flyout by `FlyoutController`.
  /// Defaults to `Colors.black.withValues(alpha: 0.3)` (matching `fluent_ui`).
  final Color? barrierColor;

  final Duration settleDelay;
  final Object? invalidationKey;

  /// Optional overrides for widget tests.
  final GlobalKey? mainContentKey;
  final GlobalKey? playbackControllerKey;
  final String? pathOverride;
  final ValueChanged<bool>? onCacheStateChanged;

  @override
  Widget build(BuildContext context) {
    final isPlaying = context.select<PlaybackStatusProvider, bool>(
      (p) => p.playbackStatus.state == PlaybackState.playing,
    );
    final path = pathOverride ??
        context.select<RouterPathProvider?, String?>((p) => p?.path);

    return _StaticMenuFlyoutGate(
      items: items,
      color: color,
      shape: shape,
      shadowColor: shadowColor,
      elevation: elevation,
      constraints: constraints,
      padding: padding,
      barrierColor: barrierColor ?? Colors.black.withValues(alpha: 0.3),
      settleDelay: settleDelay,
      invalidationKey: invalidationKey,
      isPlaying: isPlaying,
      path: path,
      mainContentKey: mainContentKey ?? mainContentRepaintKey,
      playbackControllerKey:
          playbackControllerKey ?? playbackControllerRepaintKey,
      onCacheStateChanged: onCacheStateChanged,
    );
  }
}

class _StaticMenuFlyoutGate extends StatefulWidget {
  const _StaticMenuFlyoutGate({
    required this.items,
    required this.color,
    required this.shape,
    required this.shadowColor,
    required this.elevation,
    required this.constraints,
    required this.padding,
    required this.barrierColor,
    required this.settleDelay,
    required this.invalidationKey,
    required this.isPlaying,
    required this.path,
    required this.mainContentKey,
    required this.playbackControllerKey,
    required this.onCacheStateChanged,
  });

  final List<MenuFlyoutItemBase> items;
  final Color? color;
  final ShapeBorder? shape;
  final Color shadowColor;
  final double elevation;
  final BoxConstraints? constraints;
  final EdgeInsetsGeometry? padding;
  final Color barrierColor;
  final Duration settleDelay;
  final Object? invalidationKey;
  final bool isPlaying;
  final String? path;
  final GlobalKey mainContentKey;
  final GlobalKey playbackControllerKey;
  final ValueChanged<bool>? onCacheStateChanged;

  @override
  State<_StaticMenuFlyoutGate> createState() => _StaticMenuFlyoutGateState();
}

class _StaticMenuFlyoutGateState extends State<_StaticMenuFlyoutGate> {
  final _flyoutBoxKey = GlobalKey(debugLabel: 'staticMenuFlyoutBox');
  Timer? _settleTimer;
  ui.Image? _cachedBackdrop;
  int _captureGeneration = 0;
  int _activePointers = 0;
  bool _isScrolling = false;

  Brightness? _lastBrightness;
  Size? _lastSize;
  double? _lastDpr;
  bool _hasRecordedEnvironment = false;

  bool get _canScheduleCache =>
      widget.isPlaying &&
      isEligibleStaticSnapshotRoute(widget.path) &&
      _activePointers == 0 &&
      !_isScrolling;

  @override
  void initState() {
    super.initState();
    _scheduleIfEligible();
  }

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    final brightness = FluentTheme.maybeOf(context)?.brightness;
    final size = MediaQuery.sizeOf(context);
    final dpr = MediaQuery.devicePixelRatioOf(context);

    if (!_hasRecordedEnvironment) {
      _hasRecordedEnvironment = true;
      _lastBrightness = brightness;
      _lastSize = size;
      _lastDpr = dpr;
      return;
    }

    if (brightness != _lastBrightness || size != _lastSize || dpr != _lastDpr) {
      _lastBrightness = brightness;
      _lastSize = size;
      _lastDpr = dpr;
      _invalidateAndReschedule();
    }
  }

  @override
  void didUpdateWidget(covariant _StaticMenuFlyoutGate oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.path != widget.path ||
        oldWidget.isPlaying != widget.isPlaying ||
        oldWidget.settleDelay != widget.settleDelay ||
        oldWidget.invalidationKey != widget.invalidationKey ||
        oldWidget.color != widget.color ||
        oldWidget.shape != widget.shape ||
        oldWidget.barrierColor != widget.barrierColor ||
        oldWidget.constraints != widget.constraints ||
        oldWidget.padding != widget.padding ||
        oldWidget.items.length != widget.items.length) {
      if (oldWidget.path != widget.path) {
        _isScrolling = false;
      }
      _invalidateAndReschedule();
    }
  }

  @override
  void dispose() {
    _settleTimer?.cancel();
    _settleTimer = null;
    _captureGeneration++;
    _cachedBackdrop?.dispose();
    _cachedBackdrop = null;
    super.dispose();
  }

  void _clearCache({bool notify = true}) {
    _captureGeneration++;
    final hadCache = _cachedBackdrop != null;
    _cachedBackdrop?.dispose();
    _cachedBackdrop = null;
    if (hadCache && notify) {
      widget.onCacheStateChanged?.call(false);
      if (mounted) setState(() {});
    }
  }

  void _invalidateAndReschedule() {
    _settleTimer?.cancel();
    _settleTimer = null;
    _clearCache();
    _scheduleIfEligible();
  }

  void _invalidateWithoutReschedule() {
    _settleTimer?.cancel();
    _settleTimer = null;
    _clearCache();
  }

  void _scheduleIfEligible() {
    if (!_canScheduleCache) return;
    _settleTimer = Timer(widget.settleDelay, () {
      _settleTimer = null;
      if (!mounted || !_canScheduleCache) return;
      _captureBackdrop();
    });
  }

  Future<ui.Image?> _captureBoundary(GlobalKey key, double dpr) async {
    final renderObject = key.currentContext?.findRenderObject();
    if (renderObject is! RenderRepaintBoundary || !renderObject.hasSize) {
      return null;
    }
    if (renderObject.debugNeedsPaint) {
      return null;
    }
    return renderObject.toImage(pixelRatio: dpr);
  }

  Rect? _globalRectOf(GlobalKey key) {
    final renderObject = key.currentContext?.findRenderObject();
    if (renderObject is! RenderBox || !renderObject.hasSize) {
      return null;
    }
    final topLeft = renderObject.localToGlobal(Offset.zero);
    return topLeft & renderObject.size;
  }

  Future<void> _captureBackdrop() async {
    final gen = ++_captureGeneration;
    if (!mounted) return;

    final theme = FluentTheme.of(context);
    final dpr = MediaQuery.devicePixelRatioOf(context);
    final flyoutRect = _globalRectOf(_flyoutBoxKey);
    if (flyoutRect == null || flyoutRect.isEmpty) {
      return;
    }

    final physW = (flyoutRect.width * dpr).ceil();
    final physH = (flyoutRect.height * dpr).ceil();
    if (physW <= 0 || physH <= 0) return;

    final playbackRect = _globalRectOf(widget.playbackControllerKey);
    final mainRect = _globalRectOf(widget.mainContentKey);

    ui.Image? playbackImage;
    ui.Image? mainImage;
    ui.Image? rawBackdrop;
    ui.Image? finalBackdrop;

    try {
      final results = await Future.wait<ui.Image?>([
        _captureBoundary(widget.playbackControllerKey, dpr),
        _captureBoundary(widget.mainContentKey, dpr),
      ]);
      playbackImage = results[0];
      mainImage = results[1];

      if (!mounted || gen != _captureGeneration || !_canScheduleCache) {
        return;
      }
      if (playbackImage == null && mainImage == null) {
        return;
      }

      // Pad by 3 * sigma so the Gaussian blur samples real surrounding pixels
      // instead of transparent edges around the flyout rectangle.
      const double blurMargin = kBlurAmount * 3.0;
      final paddedGlobalRect = flyoutRect.inflate(blurMargin);
      final padPhysW = (paddedGlobalRect.width * dpr).ceil();
      final padPhysH = (paddedGlobalRect.height * dpr).ceil();

      // Pass 1: Composite root background + playbackController + mainContent +
      // FlyoutController's modal barrier (exact bottom-to-top Z-order).
      final rawRecorder = ui.PictureRecorder();
      final rawCanvas = Canvas(
        rawRecorder,
        Rect.fromLTWH(0, 0, padPhysW.toDouble(), padPhysH.toDouble()),
      );
      rawCanvas.scale(dpr, dpr);
      rawCanvas.translate(-paddedGlobalRect.left, -paddedGlobalRect.top);

      rawCanvas.drawRect(
        paddedGlobalRect,
        Paint()..color = theme.micaBackgroundColor,
      );

      if (playbackImage != null && playbackRect != null) {
        rawCanvas.drawImageRect(
          playbackImage,
          Rect.fromLTWH(
            0,
            0,
            playbackImage.width.toDouble(),
            playbackImage.height.toDouble(),
          ),
          playbackRect,
          Paint()..filterQuality = FilterQuality.none,
        );
      }

      if (mainImage != null && mainRect != null) {
        rawCanvas.drawImageRect(
          mainImage,
          Rect.fromLTWH(
            0,
            0,
            mainImage.width.toDouble(),
            mainImage.height.toDouble(),
          ),
          mainRect,
          Paint()..filterQuality = FilterQuality.none,
        );
      }

      if (widget.barrierColor.a > 0) {
        rawCanvas.drawRect(
          paddedGlobalRect,
          Paint()..color = widget.barrierColor,
        );
      }

      final rawPicture = rawRecorder.endRecording();
      rawBackdrop = await rawPicture.toImage(padPhysW, padPhysH);
      rawPicture.dispose();

      if (!mounted || gen != _captureGeneration || !_canScheduleCache) {
        return;
      }

      // Pass 2: Blur padded backdrop + apply exact _AcrylicPainter passes on
      // the cropped flyout-sized layer.
      final tint = AcrylicHelper.getEffectiveTintColor(
        theme.acrylicBackgroundColor,
        AcrylicHelper.getTintOpacityModifier(theme.acrylicBackgroundColor),
      );
      final luminosityColor = AcrylicHelper.getLuminosityColor(
        tint,
        kDefaultAcrylicAlpha,
      );

      final offsetX = (flyoutRect.left - paddedGlobalRect.left) * dpr;
      final offsetY = (flyoutRect.top - paddedGlobalRect.top) * dpr;

      final finalRecorder = ui.PictureRecorder();
      final finalCanvas = Canvas(
        finalRecorder,
        Rect.fromLTWH(0, 0, physW.toDouble(), physH.toDouble()),
      );
      finalCanvas.saveLayer(
        Rect.fromLTWH(0, 0, physW.toDouble(), physH.toDouble()),
        Paint(),
      );
      finalCanvas.saveLayer(
        Rect.fromLTWH(-offsetX, -offsetY, padPhysW.toDouble(), padPhysH.toDouble()),
        Paint()
          ..imageFilter = ui.ImageFilter.blur(
            sigmaX: kBlurAmount * dpr,
            sigmaY: kBlurAmount * dpr,
            tileMode: ui.TileMode.clamp,
          ),
      );
      finalCanvas.drawImage(
        rawBackdrop,
        Offset(-offsetX, -offsetY),
        Paint()..filterQuality = FilterQuality.none,
      );
      finalCanvas.restore();

      _AcrylicBackdropPainter(
        luminosityColor: luminosityColor,
        tintColor: tint,
      ).paintOnCanvas(finalCanvas);

      finalCanvas.restore();

      final finalPicture = finalRecorder.endRecording();
      finalBackdrop = await finalPicture.toImage(physW, physH);
      finalPicture.dispose();

      if (!mounted || gen != _captureGeneration || !_canScheduleCache) {
        finalBackdrop.dispose();
        finalBackdrop = null;
        return;
      }

      _cachedBackdrop?.dispose();
      _cachedBackdrop = finalBackdrop;
      finalBackdrop = null;
      widget.onCacheStateChanged?.call(true);
      setState(() {});
    } catch (_) {
      finalBackdrop?.dispose();
    } finally {
      playbackImage?.dispose();
      mainImage?.dispose();
      rawBackdrop?.dispose();
    }
  }

  void _handlePointerDown(PointerDownEvent _) {
    _activePointers++;
    _invalidateAndReschedule();
  }

  void _handlePointerUpOrCancel(PointerEvent _) {
    if (_activePointers > 0) {
      _activePointers--;
    }
    _invalidateAndReschedule();
  }

  void _handlePointerActivity(PointerEvent _) {
    _invalidateAndReschedule();
  }

  bool _handleScrollNotification(ScrollNotification notification) {
    if (notification is ScrollStartNotification) {
      _isScrolling = true;
      _invalidateWithoutReschedule();
    } else if (notification is ScrollEndNotification) {
      _isScrolling = false;
      _invalidateAndReschedule();
    } else if (_isScrolling) {
      if (_cachedBackdrop != null || _settleTimer != null) {
        _invalidateWithoutReschedule();
      }
    } else {
      _invalidateAndReschedule();
    }
    return false;
  }

  KeyEventResult _handleKeyEvent(FocusNode _, KeyEvent _) {
    _invalidateAndReschedule();
    return KeyEventResult.ignored;
  }

  @override
  Widget build(BuildContext context) {
    final theme = FluentTheme.of(context);
    final resolvedShape = widget.shape ?? _defaultFlyoutShape(theme);
    final disabled = DisableAcrylic.of(context) != null;

    final tint = AcrylicHelper.getEffectiveTintColor(
      theme.acrylicBackgroundColor,
      AcrylicHelper.getTintOpacityModifier(theme.acrylicBackgroundColor),
    );
    final luminosityColor = AcrylicHelper.getLuminosityColor(
      tint,
      disabled ? 1.0 : kDefaultAcrylicAlpha,
    );

    final cached = disabled ? null : _cachedBackdrop;

    // Layer 0: Swappable backdrop (live BackdropFilter + _AcrylicBackdropPainter,
    // or cached native-resolution ui.Image).
    final Widget backdropLayer;
    if (disabled) {
      backdropLayer = Positioned.fill(
        child: CustomPaint(
          painter: _AcrylicBackdropPainter(
            luminosityColor: luminosityColor,
            tintColor: tint.withValues(alpha: 1.0),
          ),
        ),
      );
    } else if (cached != null) {
      backdropLayer = Positioned.fill(
        child: RawImage(image: cached, fit: BoxFit.fill),
      );
    } else {
      backdropLayer = Positioned.fill(
        child: BackdropFilter(
          filter: ui.ImageFilter.blur(
            sigmaX: kBlurAmount,
            sigmaY: kBlurAmount,
          ),
          child: CustomPaint(
            painter: _AcrylicBackdropPainter(
              luminosityColor: luminosityColor,
              tintColor: tint,
            ),
          ),
        ),
      );
    }

    // Layer 2: Persistent menu content (identical to FlyoutContent + MenuFlyout)
    // kept mounted across live <-> cached transitions so taps are never lost.
    final menuContent = m.Material(
      type: m.MaterialType.transparency,
      textStyle: _inheritFontFamilies(
        m.Theme.of(context).textTheme.bodyMedium!,
        DefaultTextStyle.of(context).style,
      ),
      shape: widget.shape,
      child: Container(
        constraints: widget.constraints,
        decoration: ShapeDecoration(
          color:
              widget.color ?? theme.menuColor.withValues(alpha: kMenuColorOpacity),
          shape: resolvedShape,
        ),
        padding: EdgeInsets.zero,
        child: DefaultTextStyle.merge(
          style: theme.typography.body,
          child: ScrollConfiguration(
            behavior: const _MenuScrollBehavior(),
            child: SingleChildScrollView(
              padding: widget.padding,
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                mainAxisSize: MainAxisSize.min,
                children: [
                  for (final item in widget.items)
                    KeyedSubtree(key: item.key, child: item.build(context)),
                ],
              ),
            ),
          ),
        ),
      ),
    );

    return Listener(
      behavior: HitTestBehavior.translucent,
      onPointerDown: _handlePointerDown,
      onPointerUp: _handlePointerUpOrCancel,
      onPointerCancel: _handlePointerUpOrCancel,
      onPointerSignal: _handlePointerActivity,
      onPointerHover: _handlePointerActivity,
      child: Focus(
        canRequestFocus: false,
        skipTraversal: true,
        onKeyEvent: _handleKeyEvent,
        child: NotificationListener<ScrollNotification>(
          onNotification: _handleScrollNotification,
          child: PhysicalModel(
            elevation: widget.elevation,
            color: Colors.transparent,
            shadowColor: widget.shadowColor,
            child: DecoratedBox(
              key: _flyoutBoxKey,
              decoration: ShapeDecoration(
                shape: resolvedShape,
                shadows: [
                  BoxShadow(
                    color: widget.shadowColor.withValues(alpha: 0.13),
                    blurRadius: 0.9 * widget.elevation,
                    offset: Offset(0, 0.4 * widget.elevation),
                  ),
                  BoxShadow(
                    color: widget.shadowColor.withValues(alpha: 0.11),
                    blurRadius: 0.225 * widget.elevation,
                    offset: Offset(0, 0.085 * widget.elevation),
                  ),
                ],
              ),
              child: ClipPath(
                clipper: ShapeBorderClipper(shape: resolvedShape),
                child: Stack(
                  fit: StackFit.passthrough,
                  children: [
                    backdropLayer,
                    if (!disabled)
                      const Positioned.fill(
                        child: Opacity(
                          opacity: 0.02,
                          child: DecoratedBox(
                            decoration: BoxDecoration(
                              image: DecorationImage(
                                image: AssetImage(
                                  'assets/AcrylicNoise.png',
                                  package: 'fluent_ui',
                                ),
                                alignment: AlignmentDirectional.topStart,
                                repeat: ImageRepeat.repeat,
                              ),
                              backgroundBlendMode: BlendMode.srcOver,
                              color: Colors.transparent,
                            ),
                          ),
                        ),
                      ),
                    menuContent,
                  ],
                ),
              ),
            ),
          ),
        ),
      ),
    );
  }
}
