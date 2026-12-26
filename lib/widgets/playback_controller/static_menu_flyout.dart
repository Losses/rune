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

/// Maximum consecutive frames to retry capturing backdrop layers when a
/// boundary is dirty (`debugNeedsPaint == true`) or not yet laid out.
const int _kMaxCaptureRetries = 10;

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

/// A pixel-exact drop-in replacement for [FlyoutContent] that keeps a single
/// persistent interactive widget tree and swaps only its bottom acrylic
/// backdrop layer (`BackdropFilter` + `_AcrylicPainter`) to a pre-composited
/// native-resolution [ui.Image] after [settleDelay] idle while playing on an
/// eligible non-dynamic route.
class StaticFlyoutContent extends StatelessWidget {
  const StaticFlyoutContent({
    super.key,
    required this.child,
    this.color,
    this.shape,
    this.padding = const EdgeInsets.all(8.0),
    this.shadowColor = Colors.black,
    this.elevation = 8.0,
    this.constraints,
    this.useAcrylic = true,
    this.barrierColor,
    this.settleDelay = kStaticContentSnapshotSettleDelay,
    this.invalidationKey,
    this.invalidateOnChildInteraction = true,
    this.mainContentKey,
    this.navigationBarKey,
    this.playbackControllerKey,
    this.mainContentBehindChromeOverride,
    this.pathOverride,
    this.onCacheStateChanged,
    this.onLayerCaptured,
  });

  final Widget child;
  final Color? color;
  final ShapeBorder? shape;
  final EdgeInsetsGeometry padding;
  final Color shadowColor;
  final double elevation;
  final BoxConstraints? constraints;
  final bool useAcrylic;

  /// Modal barrier color painted behind the flyout by `FlyoutController`.
  /// Defaults to `Colors.black.withValues(alpha: 0.3)` (matching `fluent_ui`).
  final Color? barrierColor;

  final Duration settleDelay;
  final Object? invalidationKey;

  /// When false, pointer, hover, scroll, and key events inside the flyout do
  /// not invalidate the cached static backdrop. Useful for scrollable or
  /// interactive flyouts such as the playback queue.
  final bool invalidateOnChildInteraction;

  /// Optional overrides for widget tests.
  final GlobalKey? mainContentKey;
  final GlobalKey? navigationBarKey;
  final GlobalKey? playbackControllerKey;
  final bool? mainContentBehindChromeOverride;
  final String? pathOverride;
  final ValueChanged<bool>? onCacheStateChanged;
  final ValueChanged<String>? onLayerCaptured;

  @override
  Widget build(BuildContext context) {
    final isPlaying = context.select<PlaybackStatusProvider?, bool>(
      (p) => p?.playbackStatus.state == PlaybackState.playing,
    );
    final path =
        pathOverride ??
        context.select<RouterPathProvider?, String?>((p) => p?.path);

    return _StaticFlyoutContentGate(
      color: color,
      shape: shape,
      padding: padding,
      shadowColor: shadowColor,
      elevation: elevation,
      constraints: constraints,
      useAcrylic: useAcrylic,
      barrierColor: barrierColor ?? Colors.black.withValues(alpha: 0.3),
      settleDelay: settleDelay,
      invalidationKey: invalidationKey,
      invalidateOnChildInteraction: invalidateOnChildInteraction,
      isPlaying: isPlaying,
      path: path,
      mainContentKey: mainContentKey ?? mainContentRepaintKey,
      navigationBarKey: navigationBarKey ?? navigationBarRepaintKey,
      playbackControllerKey:
          playbackControllerKey ?? playbackControllerRepaintKey,
      mainContentBehindChromeOverride: mainContentBehindChromeOverride,
      onCacheStateChanged: onCacheStateChanged,
      onLayerCaptured: onLayerCaptured,
      child: child,
    );
  }
}

class _StaticFlyoutContentGate extends StatefulWidget {
  const _StaticFlyoutContentGate({
    required this.child,
    required this.color,
    required this.shape,
    required this.padding,
    required this.shadowColor,
    required this.elevation,
    required this.constraints,
    required this.useAcrylic,
    required this.barrierColor,
    required this.settleDelay,
    required this.invalidationKey,
    required this.invalidateOnChildInteraction,
    required this.isPlaying,
    required this.path,
    required this.mainContentKey,
    required this.navigationBarKey,
    required this.playbackControllerKey,
    required this.mainContentBehindChromeOverride,
    required this.onCacheStateChanged,
    required this.onLayerCaptured,
  });

  final Widget child;
  final Color? color;
  final ShapeBorder? shape;
  final EdgeInsetsGeometry padding;
  final Color shadowColor;
  final double elevation;
  final BoxConstraints? constraints;
  final bool useAcrylic;
  final Color barrierColor;
  final Duration settleDelay;
  final Object? invalidationKey;
  final bool invalidateOnChildInteraction;
  final bool isPlaying;
  final String? path;
  final GlobalKey mainContentKey;
  final GlobalKey navigationBarKey;
  final GlobalKey playbackControllerKey;
  final bool? mainContentBehindChromeOverride;
  final ValueChanged<bool>? onCacheStateChanged;
  final ValueChanged<String>? onLayerCaptured;

  @override
  State<_StaticFlyoutContentGate> createState() =>
      _StaticFlyoutContentGateState();
}

class _StaticFlyoutContentGateState extends State<_StaticFlyoutContentGate> {
  final _flyoutBoxKey = GlobalKey(debugLabel: 'staticFlyoutContentBox');
  Timer? _settleTimer;
  ui.Image? _cachedBackdrop;
  int _captureGeneration = 0;
  int _captureRetryCount = 0;
  bool _captureRetryScheduled = false;
  int _activePointers = 0;
  bool _isScrolling = false;

  Brightness? _lastBrightness;
  Size? _lastSize;
  double? _lastDpr;
  bool _hasRecordedEnvironment = false;

  bool get _canScheduleCache =>
      widget.useAcrylic &&
      widget.isPlaying &&
      isEligibleStaticFlyoutRoute(widget.path) &&
      (!widget.invalidateOnChildInteraction ||
          (_activePointers == 0 && !_isScrolling));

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
  void didUpdateWidget(covariant _StaticFlyoutContentGate oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.path != widget.path ||
        oldWidget.isPlaying != widget.isPlaying ||
        oldWidget.useAcrylic != widget.useAcrylic ||
        oldWidget.settleDelay != widget.settleDelay ||
        oldWidget.invalidationKey != widget.invalidationKey ||
        oldWidget.invalidateOnChildInteraction !=
            widget.invalidateOnChildInteraction ||
        oldWidget.color != widget.color ||
        oldWidget.shape != widget.shape ||
        oldWidget.barrierColor != widget.barrierColor ||
        oldWidget.constraints != widget.constraints ||
        oldWidget.padding != widget.padding ||
        oldWidget.mainContentBehindChromeOverride !=
            widget.mainContentBehindChromeOverride) {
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
    _captureRetryCount = 0;
    _captureRetryScheduled = false;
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
    _settleTimer?.cancel();
    _settleTimer = Timer(widget.settleDelay, () {
      _settleTimer = null;
      if (!mounted || !_canScheduleCache) return;
      _captureRetryCount = 0;
      _schedulePostFrameCapture();
    });
  }

  void _schedulePostFrameCapture() {
    if (_captureRetryScheduled || !mounted || !_canScheduleCache) return;
    _captureRetryScheduled = true;
    final gen = _captureGeneration;
    WidgetsBinding.instance.addPostFrameCallback((_) {
      _captureRetryScheduled = false;
      if (!mounted || gen != _captureGeneration || !_canScheduleCache) return;
      _captureBackdrop();
    });
    WidgetsBinding.instance.ensureVisualUpdate();
  }

  void _retryCaptureNextFrame(int gen) {
    if (!mounted || gen != _captureGeneration || !_canScheduleCache) return;
    if (_captureRetryCount >= _kMaxCaptureRetries) return;
    _captureRetryCount++;
    _schedulePostFrameCapture();
  }

  Rect? _globalRectOf(GlobalKey key) {
    final renderObject = key.currentContext?.findRenderObject();
    if (renderObject is! RenderBox || !renderObject.hasSize) {
      return null;
    }
    final topLeft = renderObject.localToGlobal(Offset.zero);
    return topLeft & renderObject.size;
  }

  Future<({ui.Image? image, bool needsRetry})> _captureBoundaryIfReady(
    GlobalKey key,
    String label,
    double dpr,
  ) async {
    final renderObject = key.currentContext?.findRenderObject();
    if (renderObject is! RenderRepaintBoundary || !renderObject.hasSize) {
      return (image: null, needsRetry: false);
    }
    if (renderObject.debugNeedsPaint) {
      return (image: null, needsRetry: true);
    }
    widget.onLayerCaptured?.call(label);
    final image = await renderObject.toImage(pixelRatio: dpr);
    return (image: image, needsRetry: false);
  }

  Future<void> _captureBackdrop() async {
    final gen = ++_captureGeneration;
    if (!mounted) return;

    final theme = FluentTheme.of(context);
    final dpr = MediaQuery.devicePixelRatioOf(context);
    final flyoutRect = _globalRectOf(_flyoutBoxKey);
    if (flyoutRect == null || flyoutRect.isEmpty) {
      _retryCaptureNextFrame(gen);
      return;
    }

    final physW = (flyoutRect.width * dpr).ceil();
    final physH = (flyoutRect.height * dpr).ceil();
    if (physW <= 0 || physH <= 0) return;

    // Pad by 3 * sigma so the Gaussian blur samples real surrounding pixels
    // instead of transparent edges around the flyout rectangle.
    const double blurMargin = kBlurAmount * 3.0;
    final paddedGlobalRect = flyoutRect.inflate(blurMargin);
    final padPhysW = (paddedGlobalRect.width * dpr).ceil();
    final padPhysH = (paddedGlobalRect.height * dpr).ceil();

    final mainBehind =
        widget.mainContentBehindChromeOverride ?? isMainContentBehindChrome;

    // Exact bottom-to-top Z-order matching RuneRouterFrameImplementation.
    final layerDefs = mainBehind
        ? <({String label, GlobalKey key})>[
            (label: 'mainContent', key: widget.mainContentKey),
            (label: 'playbackController', key: widget.playbackControllerKey),
            (label: 'navigationBar', key: widget.navigationBarKey),
          ]
        : <({String label, GlobalKey key})>[
            (label: 'playbackController', key: widget.playbackControllerKey),
            (label: 'navigationBar', key: widget.navigationBarKey),
            (label: 'mainContent', key: widget.mainContentKey),
          ];

    // Only capture layers whose global bounds overlap the padded flyout rect.
    // This avoids calling toImage() on 60 Hz repainting layers (such as the
    // bottom playback bar) when the flyout does not overlap them.
    final overlappingLayers =
        <({String label, GlobalKey key, Rect rect, bool directOverlap})>[];
    for (final layer in layerDefs) {
      final rect = _globalRectOf(layer.key);
      if (rect != null && !rect.isEmpty && rect.overlaps(paddedGlobalRect)) {
        overlappingLayers.add((
          label: layer.label,
          key: layer.key,
          rect: rect,
          directOverlap: rect.overlaps(flyoutRect),
        ));
      }
    }

    if (overlappingLayers.isEmpty) {
      _retryCaptureNextFrame(gen);
      return;
    }

    // If a continuously repainting playbackController only intersects the
    // 3-sigma blur margin (not the flyout itself) and has stayed dirty across
    // initial retries, skip it on this attempt so static layers still cache
    // instead of falling back to live 60 Hz BackdropFilter forever.
    final layersToCapture = _captureRetryCount >= 2
        ? overlappingLayers
              .where(
                (layer) =>
                    layer.key != widget.playbackControllerKey ||
                    layer.directOverlap ||
                    (layer.key.currentContext?.findRenderObject()
                            as RenderRepaintBoundary?)
                        ?.debugNeedsPaint !=
                        true,
              )
              .toList()
        : overlappingLayers;

    if (layersToCapture.isEmpty) {
      _retryCaptureNextFrame(gen);
      return;
    }

    final capturedImages = <({ui.Image image, Rect rect})>[];
    ui.Image? rawBackdrop;
    ui.Image? finalBackdrop;

    try {
      final results = await Future.wait(
        layersToCapture.map(
          (layer) => _captureBoundaryIfReady(layer.key, layer.label, dpr),
        ),
      );

      if (!mounted || gen != _captureGeneration || !_canScheduleCache) {
        for (final r in results) {
          r.image?.dispose();
        }
        return;
      }

      var anyNeedsRetry = false;
      for (var i = 0; i < results.length; i++) {
        final result = results[i];
        if (result.needsRetry) {
          anyNeedsRetry = true;
        }
        final img = result.image;
        if (img != null) {
          capturedImages.add((image: img, rect: layersToCapture[i].rect));
        }
      }

      if (anyNeedsRetry || capturedImages.isEmpty) {
        for (final entry in capturedImages) {
          entry.image.dispose();
        }
        capturedImages.clear();
        _retryCaptureNextFrame(gen);
        return;
      }

      // Pass 1: Composite root background + overlapping layers in Z-order +
      // FlyoutController's modal barrier.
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

      for (final entry in capturedImages) {
        rawCanvas.drawImageRect(
          entry.image,
          Rect.fromLTWH(
            0,
            0,
            entry.image.width.toDouble(),
            entry.image.height.toDouble(),
          ),
          entry.rect,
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
        Rect.fromLTWH(
          -offsetX,
          -offsetY,
          padPhysW.toDouble(),
          padPhysH.toDouble(),
        ),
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

      _captureRetryCount = 0;
      _cachedBackdrop?.dispose();
      _cachedBackdrop = finalBackdrop;
      finalBackdrop = null;
      widget.onCacheStateChanged?.call(true);
      setState(() {});
    } catch (_) {
      finalBackdrop?.dispose();
      _retryCaptureNextFrame(gen);
    } finally {
      for (final entry in capturedImages) {
        entry.image.dispose();
      }
      rawBackdrop?.dispose();
    }
  }

  void _handlePointerDown(PointerDownEvent _) {
    if (!widget.invalidateOnChildInteraction) return;
    _activePointers++;
    _invalidateAndReschedule();
  }

  void _handlePointerUpOrCancel(PointerEvent _) {
    if (!widget.invalidateOnChildInteraction) return;
    if (_activePointers > 0) {
      _activePointers--;
    }
    _invalidateAndReschedule();
  }

  void _handlePointerActivity(PointerEvent _) {
    if (!widget.invalidateOnChildInteraction) return;
    _invalidateAndReschedule();
  }

  bool _handleScrollNotification(ScrollNotification notification) {
    if (!widget.invalidateOnChildInteraction) return false;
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
    if (!widget.invalidateOnChildInteraction) return KeyEventResult.ignored;
    _invalidateAndReschedule();
    return KeyEventResult.ignored;
  }

  @override
  Widget build(BuildContext context) {
    final theme = FluentTheme.of(context);
    final resolvedShape = widget.shape ?? _defaultFlyoutShape(theme);
    final disabled = !widget.useAcrylic || DisableAcrylic.of(context) != null;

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

    // Layer 2: Persistent content matching fluent_ui Acrylic -> Material ->
    // FlyoutContent Container order exactly.
    final contentLayer = m.Material(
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
              widget.color ??
              theme.menuColor.withValues(alpha: kMenuColorOpacity),
          shape: resolvedShape,
        ),
        padding: widget.padding,
        child: DefaultTextStyle.merge(
          style: theme.typography.body,
          child: widget.child,
        ),
      ),
    );

    // Single-layer shadow matching fluent_ui's FlyoutContent:
    // PhysicalModel owns the elevation shadow; DecoratedBox holds only the
    // shape with zero duplicate BoxShadow entries.
    final Widget flyoutSurface = PhysicalModel(
      elevation: widget.elevation,
      color: Colors.transparent,
      shadowColor: widget.shadowColor,
      child: DecoratedBox(
        key: _flyoutBoxKey,
        decoration: ShapeDecoration(shape: resolvedShape),
        child: ClipPath(
          clipper: ShapeBorderClipper(shape: resolvedShape),
          child: Stack(
            fit: StackFit.passthrough,
            children: [
              backdropLayer,
              if (!disabled)
                const Positioned.fill(
                  child: DecoratedBox(
                    decoration: BoxDecoration(
                      image: DecorationImage(
                        image: AssetImage(
                          'assets/AcrylicNoise.png',
                          package: 'fluent_ui',
                        ),
                        alignment: AlignmentDirectional.topStart,
                        repeat: ImageRepeat.repeat,
                        opacity: 0.02,
                      ),
                      backgroundBlendMode: BlendMode.srcOver,
                      color: Colors.transparent,
                    ),
                  ),
                ),
              contentLayer,
            ],
          ),
        ),
      ),
    );

    if (!widget.invalidateOnChildInteraction) {
      return flyoutSurface;
    }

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
          child: flyoutSurface,
        ),
      ),
    );
  }
}

/// A pixel-exact drop-in replacement for [MenuFlyout] that delegates its surface
/// and acrylic backdrop caching to [StaticFlyoutContent].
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
    this.invalidateOnChildInteraction = true,
    this.mainContentKey,
    this.navigationBarKey,
    this.playbackControllerKey,
    this.mainContentBehindChromeOverride,
    this.pathOverride,
    this.onCacheStateChanged,
    this.onLayerCaptured,
  });

  final List<MenuFlyoutItemBase> items;
  final Color? color;
  final ShapeBorder? shape;
  final Color shadowColor;
  final double elevation;
  final BoxConstraints? constraints;
  final EdgeInsetsGeometry? padding;
  final Color? barrierColor;
  final Duration settleDelay;
  final Object? invalidationKey;
  final bool invalidateOnChildInteraction;

  /// Optional overrides for widget tests.
  final GlobalKey? mainContentKey;
  final GlobalKey? navigationBarKey;
  final GlobalKey? playbackControllerKey;
  final bool? mainContentBehindChromeOverride;
  final String? pathOverride;
  final ValueChanged<bool>? onCacheStateChanged;
  final ValueChanged<String>? onLayerCaptured;

  @override
  Widget build(BuildContext context) {
    final menuContent = ScrollConfiguration(
      behavior: const _MenuScrollBehavior(),
      child: SingleChildScrollView(
        padding: padding,
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          mainAxisSize: MainAxisSize.min,
          children: [
            for (final item in items)
              KeyedSubtree(key: item.key, child: item.build(context)),
          ],
        ),
      ),
    );

    return StaticFlyoutContent(
      color: color,
      shape: shape,
      shadowColor: shadowColor,
      elevation: elevation,
      constraints: constraints,
      padding: EdgeInsets.zero,
      barrierColor: barrierColor,
      settleDelay: settleDelay,
      invalidationKey: invalidationKey,
      invalidateOnChildInteraction: invalidateOnChildInteraction,
      mainContentKey: mainContentKey,
      navigationBarKey: navigationBarKey,
      playbackControllerKey: playbackControllerKey,
      mainContentBehindChromeOverride: mainContentBehindChromeOverride,
      pathOverride: pathOverride,
      onCacheStateChanged: onCacheStateChanged,
      onLayerCaptured: onLayerCaptured,
      child: menuContent,
    );
  }
}
