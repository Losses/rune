import 'dart:async';
import 'dart:math' as math;
import 'dart:ui' show lerpDouble;

import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter/foundation.dart'
    show ValueListenable, visibleForTesting;
import 'package:intl/intl.dart' show NumberFormat;
import 'package:provider/provider.dart';

import '../../../bindings/bindings.dart';
import '../../../providers/history_scope.dart';
import '../../../providers/request_capabilities.dart';
import '../../../utils/api/history/cosmos_library.dart';
import '../../../utils/history/history_formatters.dart';
import '../../../utils/l10n.dart';
import '../../../widgets/visualizer/visualizer_dark_theme.dart';
import '../cosmos/cosmos_camera.dart';
import '../cosmos/cosmos_map.dart';
import '../cosmos/cosmos_sky.dart'
    show CosmosSky, cosmosStarFog, cosmosStarRadius, drawCosmosGuideRings;
import 'history_metro.dart';
import 'history_raw_widgets.dart' show HistoryStageLayoutScope;

/// Deep-space charcoal backdrop shared by the Cosmos preview tile and page.
const Color kCosmosBackdropColor = Color(0xFF0E1015);

/// Shared [Hero] tag connecting the overview preview tile and the full page.
const Object kCosmosHeroTag = 'history_cosmos_hero';

/// Default orbital pose for the outer overview preview tile.
const double kCosmosPreviewYaw = .22;
const double kCosmosPreviewPitch = .40;
const double kCosmosPreviewDistance = 2.35;
const CosmosCameraPose kCosmosPreviewPose = CosmosCameraPose(
  yaw: kCosmosPreviewYaw,
  pitch: kCosmosPreviewPitch,
  distance: kCosmosPreviewDistance,
);

/// Default orbital pose matching [CosmosCamera]'s initial stage view.
const double kCosmosStageYaw = .48;
const double kCosmosStagePitch = .54;
const double kCosmosStageDistance = 2.35;
const CosmosCameraPose kCosmosStagePose = CosmosCameraPose(
  yaw: kCosmosStageYaw,
  pitch: kCosmosStagePitch,
  distance: kCosmosStageDistance,
);

/// Star record projected through [CosmosCamera] in both preview and Hero shuttle.
typedef CosmosPreviewStar = ({
  double x,
  double y,
  double z,
  double ratio,
  int plays,
});

/// Lightweight projected starfield shared between [HistoryCosmosPreview],
/// [cosmosHeroFlightShuttle], and [HistoryCosmosPage]'s frame-0 Hero surface.
class CosmosPreviewData {
  const CosmosPreviewData(
    this.length,
    this.stars, {
    this.initialHighlights = const [],
  });

  final int length;
  final List<CosmosPreviewStar> stars;

  /// The brightest star and its nearest neighbor used to compute the exact
  /// initial destination [CosmosCameraPose] before the full [CosmosMap] loads.
  final List<CosmosPosition> initialHighlights;

  static CosmosPreviewData decode(CosmosInitResponse response) {
    final map = CosmosMap.decode(response, interactive: false);
    return CosmosPreviewData.fromMap(
      map,
      maxPlays: response.maxPlays,
      totalLength: response.totalTracks,
    );
  }

  /// Builds preview starfield data directly from a loaded [CosmosMap] so
  /// Hero surfaces match [CosmosSky] star positions 1:1.
  factory CosmosPreviewData.fromMap(
    CosmosMap map, {
    int? maxPlays,
    int? totalLength,
  }) {
    var peak = maxPlays ?? 1;
    if (maxPlays == null) {
      for (final index in map.sample) {
        final plays = map.plays(index);
        if (plays > peak) peak = plays;
      }
    }
    final max = math.max(1, peak);
    final stars = <CosmosPreviewStar>[];
    for (final index in map.sample) {
      final p = map.position(index);
      final plays = map.plays(index);
      final ratio = (plays / max).clamp(0.0, 1.0);
      stars.add((x: p.x, y: p.y, z: p.z, ratio: ratio, plays: plays));
    }
    final highlights = <CosmosPosition>[];
    if (map.length > 0) {
      final brightest = map.brightest;
      highlights.add(map.position(brightest));
      final nearby = map.nearby(brightest);
      if (nearby.isNotEmpty) {
        highlights.add(map.position(nearby.first));
      }
    }
    return CosmosPreviewData(
      totalLength ?? map.length,
      stars,
      initialHighlights: highlights,
    );
  }

  /// Only known ranked tracks are lit until the projection arrives.
  factory CosmosPreviewData.fromChart(List<HistoryTrackChartEntry> tracks) {
    final peak = math.max(1, tracks.firstOrNull?.plays ?? 0);
    return CosmosPreviewData(0, [
      for (final (i, track) in tracks.indexed)
        (
          x: math.cos(i * 2.4) * .46,
          y: math.sin(i * 1.7) * .18,
          z: math.sin(i * 2.4) * .6,
          ratio: track.plays / peak,
          plays: track.plays,
        ),
    ]);
  }
}

/// Shared Hero child that carries starfield data and camera pose for seamless
/// 3D transitions inside [cosmosHeroFlightShuttle] without a hard cut or jump.
class CosmosHeroSurface extends StatelessWidget {
  const CosmosHeroSurface({
    super.key,
    required this.data,
    required this.ink,
    required this.accent,
    this.highContrast = false,
    this.pose = kCosmosStagePose,
    this.hover = false,
    this.showStars = true,
    this.starOpacity = 1.0,
    this.parallaxShift,
    this.poseResolver,
  });

  final CosmosPreviewData data;
  final Color ink;
  final Color accent;
  final bool highContrast;
  final CosmosCameraPose pose;
  final bool hover;
  final bool showStars;
  final double starOpacity;
  final ValueListenable<double>? parallaxShift;

  /// Optional synchronous pose getter used by Hero pop flights so they never
  /// lag one post-frame callback behind live camera gestures or animations.
  final CosmosCameraPose Function()? poseResolver;

  /// Returns the most up-to-date pose synchronously.
  CosmosCameraPose resolvePose() => poseResolver?.call() ?? pose;

  @override
  Widget build(BuildContext context) {
    if (!showStars || starOpacity <= 0) {
      return const ColoredBox(
        color: kCosmosBackdropColor,
        child: SizedBox.expand(),
      );
    }
    final paint = RepaintBoundary(
      child: CustomPaint(
        painter: _PreviewPainter(
          data,
          null,
          ink,
          accent,
          hover,
          highContrast: highContrast,
          pose: pose,
          parallaxShift: parallaxShift,
        ),
        size: Size.infinite,
      ),
    );
    return ColoredBox(
      color: kCosmosBackdropColor,
      child: starOpacity < 1.0
          ? Opacity(opacity: starOpacity.clamp(0.0, 1.0), child: paint)
          : paint,
    );
  }
}

/// Wraps the single [GlobalKey]-backed [CosmosSky] inside a [Hero] so
/// [cosmosHeroFlightShuttle] reparents that exact same Element/State instance
/// between the fullscreen page and the Hero flight overlay with zero second
/// painter, zero duplicate starfield, and zero crossfade handoff.
class CosmosSkyHeroBridge extends StatelessWidget {
  const CosmosSkyHeroBridge({
    super.key,
    required this.child,
    required this.buildFlightSky,
    required this.poseResolver,
    required this.railWidth,
    required this.lineRevealResolver,
    this.overlayOpacityResolver,
    this.highlightBlendResolver,
    required this.theme,
    required this.textDirection,
  });

  final Widget child;
  final Widget Function({
    required CosmosCameraPose flightPose,
    required double highlightBlend,
    required double lineReveal,
    required double overlayOpacity,
    required double railWidth,
    required double parallaxShift,
  })
  buildFlightSky;
  final CosmosCameraPose Function() poseResolver;
  final double railWidth;
  final double Function() lineRevealResolver;
  final double Function()? overlayOpacityResolver;
  final double Function()? highlightBlendResolver;
  final FluentThemeData theme;
  final TextDirection textDirection;

  @override
  Widget build(BuildContext context) => child;
}

CosmosHeroSurface? _extractHeroSurface(BuildContext context) {
  final widget = context.widget;
  if (widget is Hero) {
    final child = widget.child;
    if (child is CosmosHeroSurface) return child;
    if (child is RepaintBoundary && child.child is CosmosHeroSurface) {
      return child.child! as CosmosHeroSurface;
    }
  }
  return null;
}

CosmosSkyHeroBridge? _extractHeroBridge(BuildContext context) {
  final widget = context.widget;
  if (widget is Hero) {
    final child = widget.child;
    if (child is CosmosSkyHeroBridge) return child;
    if (child is RepaintBoundary && child.child is CosmosSkyHeroBridge) {
      return child.child! as CosmosSkyHeroBridge;
    }
  }
  return null;
}

CosmosSky? _extractShuttleSky(Widget widget) {
  Widget? node = widget is Opacity ? widget.child : widget;
  if (node is ClipRect) node = node.child;
  if (node is ClipRRect) node = node.child;
  if (node is ColoredBox) node = node.child;
  if (node is IgnorePointer) node = node.child;
  if (node is FluentTheme) node = node.child;
  if (node is Directionality) node = node.child;
  if (node is CosmosSky) return node;
  return null;
}

/// Extracts the interpolated [CosmosCameraPose] from a widget built by
/// [cosmosHeroFlightShuttle] for frame-by-frame transition verification.
@visibleForTesting
CosmosCameraPose? debugCosmosShuttlePose(Widget widget) {
  if (_extractShuttleSky(widget) case final sky?) return sky.flightPose;
  final inner = widget is Opacity ? widget.child : widget;
  final child = inner is ClipRect
      ? inner.child
      : inner is ClipRRect
      ? inner.child
      : null;
  if (child is ColoredBox && child.child is RepaintBoundary) {
    final boundary = child.child! as RepaintBoundary;
    if (boundary.child is CustomPaint) {
      final painter = (boundary.child! as CustomPaint).painter;
      if (painter is _PreviewPainter) return painter.pose;
    }
  }
  return null;
}

/// Extracts the highlight blend factor (`0.0..1.0`) from a single-instance
/// [CosmosSky] Hero shuttle for frame-by-frame transition verification.
@visibleForTesting
double? debugCosmosShuttleHighlightBlend(Widget widget) =>
    _extractShuttleSky(widget)?.highlightBlend;

/// Extracts the connecting-line reveal factor (`0.0..1.0`) from a
/// single-instance [CosmosSky] Hero shuttle.
@visibleForTesting
double? debugCosmosShuttleLineReveal(Widget widget) =>
    _extractShuttleSky(widget)?.lineReveal;

/// Extracts the canvas overlay opacity (`0.0..1.0`) from a single-instance
/// [CosmosSky] Hero shuttle.
@visibleForTesting
double? debugCosmosShuttleOverlayOpacity(Widget widget) =>
    _extractShuttleSky(widget)?.overlayOpacity;

/// Extracts the horizontal parallax shift from a widget built by
/// [cosmosHeroFlightShuttle] for frame-by-frame transition verification.
@visibleForTesting
double? debugCosmosShuttleParallaxShift(Widget widget) {
  if (_extractShuttleSky(widget) case final sky?) return sky.parallaxShift;
  final inner = widget is Opacity ? widget.child : widget;
  final child = inner is ClipRect
      ? inner.child
      : inner is ClipRRect
      ? inner.child
      : null;
  if (child is ColoredBox && child.child is RepaintBoundary) {
    final boundary = child.child! as RepaintBoundary;
    if (boundary.child is CustomPaint) {
      final painter = (boundary.child! as CustomPaint).painter;
      if (painter is _PreviewPainter) return painter.staticShift;
    }
  }
  return null;
}

/// Extracts the shuttle opacity from a widget built by
/// [cosmosHeroFlightShuttle] for frame-by-frame transition verification.
@visibleForTesting
double? debugCosmosShuttleOpacity(Widget widget) {
  if (widget is Opacity) return widget.opacity;
  if (widget is ClipRect || widget is ClipRRect) return 1.0;
  return null;
}

/// Single-instance Hero shuttle that reparents the live [GlobalKey]-backed
/// [CosmosSky] directly inside the expanding/shrinking rounded card whenever
/// the stage map is loaded.
///
/// On [HeroFlightDirection.push], [fromHeroContext] is the overview tile and
/// [toHeroContext] is the Cosmos stage (`animation`: 0.0 -> 1.0).
/// On [HeroFlightDirection.pop], Flutter swaps the heroes: [fromHeroContext] is
/// the Cosmos stage and [toHeroContext] is the overview tile (`animation`:
/// 1.0 -> 0.0).
Widget cosmosHeroFlightShuttle(
  BuildContext flightContext,
  Animation<double> animation,
  HeroFlightDirection flightDirection,
  BuildContext fromHeroContext,
  BuildContext toHeroContext,
) {
  final isPush = flightDirection == HeroFlightDirection.push;
  final fromSurface = _extractHeroSurface(fromHeroContext);
  final toSurface = _extractHeroSurface(toHeroContext);
  final tileSurface = isPush ? fromSurface : toSurface;
  final stageSurface = isPush ? toSurface : fromSurface;
  final initialStageBridge = _extractHeroBridge(
    isPush ? toHeroContext : fromHeroContext,
  );
  final surface = (stageSurface != null && stageSurface.data.stars.isNotEmpty)
      ? stageSurface
      : tileSurface;
  final tilePose = tileSurface?.resolvePose() ?? kCosmosPreviewPose;
  var trackedStagePose =
      initialStageBridge?.poseResolver() ??
      stageSurface?.resolvePose() ??
      kCosmosStagePose;
  var lastRawT = animation.value;
  final tileShift = tileSurface?.parallaxShift?.value ?? 0.0;
  final initialPopLineReveal = isPush
      ? 0.0
      : (initialStageBridge?.lineRevealResolver() ?? 0.0).clamp(0.0, 1.0);
  final initialPopOverlayOpacity = isPush
      ? 0.0
      : (initialStageBridge?.overlayOpacityResolver?.call() ?? 1.0).clamp(
          0.0,
          1.0,
        );
  final initialPopHighlightBlend = isPush
      ? 0.0
      : (initialStageBridge?.highlightBlendResolver?.call() ?? 1.0).clamp(
          0.0,
          1.0,
        );
  final fromHero = fromHeroContext.widget;
  final toHero = toHeroContext.widget;
  final fromChild = fromHero is Hero ? fromHero.child : fromHero;
  final toChild = toHero is Hero ? toHero.child : toHero;
  final tileChild = isPush ? fromChild : toChild;
  final stageChild = isPush ? toChild : fromChild;

  return AnimatedBuilder(
    animation: animation,
    builder: (context, _) {
      final rawT = animation.value.clamp(0.0, 1.0);
      final double t = isPush
          ? HistoryMetro.ease.transform(rawT)
          : (1.0 - HistoryMetro.ease.transform(1.0 - rawT));
      final liveBridge = (isPush && toHeroContext.mounted)
          ? (_extractHeroBridge(toHeroContext) ?? initialStageBridge)
          : initialStageBridge;
      final liveStageSurface = (isPush && toHeroContext.mounted)
          ? (_extractHeroSurface(toHeroContext) ?? stageSurface)
          : stageSurface;
      if (isPush) {
        final liveStagePose =
            liveBridge?.poseResolver() ?? liveStageSurface?.resolvePose();
        final deltaT = (rawT - lastRawT).clamp(0.0, 1.0);
        if (liveStagePose != null && liveStagePose != trackedStagePose) {
          final blend = rawT >= 0.99
              ? 1.0
              : (deltaT > 0 ? 1.0 - math.exp(-9.5 * deltaT) : 0.0);
          if (blend >= 1.0) {
            trackedStagePose = liveStagePose;
          } else if (blend > 0) {
            trackedStagePose = CosmosCameraPose.lerp(
              trackedStagePose,
              liveStagePose,
              blend,
            );
          }
        }
        lastRawT = rawT;
      }
      final pose = CosmosCameraPose.lerp(tilePose, trackedStagePose, t);
      final currentShift = lerpDouble(tileShift, 0.0, t)!;
      if (liveBridge != null) {
        final popExit = 1.0 -
            HistoryMetro.exit.transform(((1.0 - rawT) / 0.38).clamp(0.0, 1.0));
        final highlightBlend = isPush
            ? 0.0
            : (initialPopHighlightBlend * popExit).clamp(0.0, 1.0);
        final railWidth = lerpDouble(
          0.0,
          liveBridge.railWidth,
          t.clamp(0.0, 1.0),
        )!;
        final lineReveal = isPush
            ? 0.0
            : (initialPopLineReveal * popExit).clamp(0.0, 1.0);
        final overlayOpacity = isPush
            ? 0.0
            : (initialPopOverlayOpacity * popExit).clamp(0.0, 1.0);
        return ClipRect(
          child: ColoredBox(
            color: kCosmosBackdropColor,
            child: IgnorePointer(
              child: FluentTheme(
                data: liveBridge.theme,
                child: Directionality(
                  textDirection: liveBridge.textDirection,
                  child: liveBridge.buildFlightSky(
                    flightPose: pose,
                    highlightBlend: highlightBlend,
                    lineReveal: lineReveal,
                    overlayOpacity: overlayOpacity,
                    railWidth: railWidth,
                    parallaxShift: currentShift,
                  ),
                ),
              ),
            ),
          ),
        );
      }
      final activeSurface =
          (liveStageSurface != null && liveStageSurface.data.stars.isNotEmpty)
          ? liveStageSurface
          : surface;
      if (activeSurface != null) {
        return ClipRect(
          child: ColoredBox(
            color: kCosmosBackdropColor,
            child: RepaintBoundary(
              child: CustomPaint(
                painter: _PreviewPainter(
                  activeSurface.data,
                  null,
                  activeSurface.ink,
                  activeSurface.accent,
                  false,
                  highContrast: activeSurface.highContrast,
                  pose: pose,
                  staticShift: currentShift,
                ),
                size: Size.infinite,
              ),
            ),
          ),
        );
      }
      return ClipRect(
        child: ColoredBox(
          color: kCosmosBackdropColor,
          child: RepaintBoundary(
            child: Stack(
              fit: StackFit.expand,
              children: [
                Opacity(opacity: (1 - t).clamp(0.0, 1.0), child: tileChild),
                Opacity(opacity: t.clamp(0.0, 1.0), child: stageChild),
              ],
            ),
          ),
        ),
      );
    },
  );
}

/// A non-interactive preview for the overview pane's accessible link. The
/// bounded sample is requested only once the pane approaches the viewport.
class HistoryCosmosPreview extends StatefulWidget {
  const HistoryCosmosPreview({
    super.key,
    required this.scope,
    this.todayLocalDate,
    required this.tracks,
    this.litTracks,
    this.library = const CosmosLibrary(),
  });

  final int? litTracks;
  final HistoryPeriodScope scope;
  final String? todayLocalDate;
  final List<HistoryTrackChartEntry> tracks;
  final CosmosLibrary library;

  @override
  State<HistoryCosmosPreview> createState() => _HistoryCosmosPreviewState();
}

class _HistoryCosmosPreviewState extends State<HistoryCosmosPreview> {
  final _shift = ValueNotifier<double>(0);
  late Size _viewport;
  ScrollPosition? _scroll;
  CosmosPreviewData? _map;
  int _requested = 0;
  int? _generation;
  bool _loaded = false;
  bool _available = false;
  bool _scheduled = false;
  bool _reduced = false;

  @override
  void initState() {
    super.initState();
    _seedFromCache(context.read<HistoryScopeProvider?>());
  }

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    // A resize can reveal the preview without moving the scroll position.
    _viewport = MediaQuery.sizeOf(context);
    final scroll = Scrollable.maybeOf(context)?.position;
    if (_scroll != scroll) {
      _scroll?.removeListener(_scheduleFrame);
      _scroll = scroll?..addListener(_scheduleFrame);
    }
    _reduced =
        MediaQuery.disableAnimationsOf(context) ||
        MediaQuery.accessibleNavigationOf(context);
    final scopeProvider = context.watch<HistoryScopeProvider?>();
    final generation = scopeProvider?.libraryGeneration;
    final available = libraryRequestAvailable(
      context,
      (p) => p.cosmosInitRequest,
      listen: true,
    );
    if (_generation != generation || _available != available) {
      _generation = generation;
      _available = available;
      _reset(scopeProvider);
    } else if (_map == null) {
      _seedFromCache(scopeProvider);
    }
    _scheduleFrame();
  }

  @override
  void didUpdateWidget(HistoryCosmosPreview oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (widget.scope != oldWidget.scope ||
        widget.todayLocalDate != oldWidget.todayLocalDate ||
        widget.library != oldWidget.library) {
      _reset(context.read<HistoryScopeProvider?>());
      _scheduleFrame();
    }
  }

  void _seedFromCache(HistoryScopeProvider? scopeProvider) {
    final today =
        widget.todayLocalDate ??
        scopeProvider?.todayLocalDate ??
        formatLocalDate(DateTime.now());
    final cached = scopeProvider?.cachedCosmosPreview(widget.scope, today);
    if (cached == null) return;
    _map = CosmosPreviewData.decode(cached);
    _lit = cached.litTracks;
    _brightest = cached.brightestTrackKey;
  }

  void _reset([HistoryScopeProvider? scopeProvider]) {
    _requested++;
    _loaded = false;
    _map = null;
    _brightest = null;
    _lit = 0;
    _seedFromCache(scopeProvider);
  }

  void _scheduleFrame() {
    if (_scheduled || !mounted) return;
    _scheduled = true;
    WidgetsBinding.instance.addPostFrameCallback((_) {
      _scheduled = false;
      if (!mounted) return;
      final rect = HistoryStageLayoutScope.paneBounds(context);
      if (rect == null ||
          !rect.overlaps((Offset.zero & _viewport).inflate(80))) {
        return;
      }
      final horizontal = _scroll?.axis == Axis.horizontal;
      final center = horizontal ? rect.center.dx : rect.center.dy;
      final extent = horizontal ? _viewport.width : _viewport.height;
      _shift.value = _reduced
          ? 0
          : (center - extent / 2) * (horizontal ? 1 : .25);
      if (!_loaded && _available && ModalRoute.isCurrentOf(context) != false) {
        _loaded = true;
        unawaited(_load(++_requested));
      }
    });
  }

  Future<void> _load(int request) async {
    try {
      final today =
          widget.todayLocalDate ??
          context.read<HistoryScopeProvider?>()?.todayLocalDate ??
          formatLocalDate(DateTime.now());
      final response = await widget.library.map(
        widget.scope,
        today,
        0,
        previewOnly: true,
      );
      if (!mounted || request != _requested) return;
      context.read<HistoryScopeProvider?>()?.cacheCosmosPreview(
        widget.scope,
        today,
        response,
      );
      final map = CosmosPreviewData.decode(response);
      setState(() {
        _map = map;
        _lit = response.litTracks;
        _brightest = response.brightestTrackKey;
      });
    } catch (_) {
      // The linked map owns the retry affordance. The overview still shows
      // the known top tracks, without guessing the library's star count.
    }
  }

  int _lit = 0;
  String? _brightest;

  @override
  void dispose() {
    _scroll?.removeListener(_scheduleFrame);
    _shift.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final appTheme = FluentTheme.of(context);
    final darkTheme = appTheme.brightness.isDark
        ? appTheme
        : darkVariantOf(appTheme);
    return FluentTheme(
      data: darkTheme,
      child: Builder(builder: _buildThemed),
    );
  }

  Widget _buildThemed(BuildContext context) {
    final m = HistoryMetro.of(context);
    final s = S.of(context);
    final map = _map;
    final lit = map != null && map.length > 0;
    final top = map != null
        ? (_brightest == null
              ? null
              : widget.tracks.where((t) => t.trackKey == _brightest).firstOrNull)
        : widget.tracks.firstOrNull;
    final count = lit ? _lit : widget.litTracks;
    final format = NumberFormat.decimalPattern(
      verifiedHistoryDateLocale(context),
    );
    final summary = [
      if (lit)
        '${s.historyCosmosLit} $_lit / ${map.length}'
      else if (count != null)
        '${s.historyCosmosLit} $count',
      if (top != null) '${s.historyTopTrack} ${top.title}, ${top.artist}',
      s.historyTrackMap,
    ].join('. ');
    final sky = map ?? CosmosPreviewData.fromChart(widget.tracks);
    return Semantics(
      label: summary,
      excludeSemantics: true,
      child: MouseRegion(
        onEnter: (_) => setState(() => _hovered = true),
        onExit: (_) => setState(() => _hovered = false),
        child: LayoutBuilder(
          builder: (context, bounds) {
            final small = bounds.maxWidth < 245 || bounds.maxHeight < 175;
            final pad = small ? 8.0 : 20.0;
            final maxWidth = (bounds.maxWidth - pad * 2).clamp(1.0, 360.0);
            final compact = small || bounds.maxHeight < 660;
            final skyBackdrop = ColoredBox(
              color: kCosmosBackdropColor,
              child: RepaintBoundary(
                child: Stack(
                  fit: StackFit.expand,
                  clipBehavior: Clip.hardEdge,
                  children: [
                    for (final layer in _Layer.values)
                      _drifting(
                        layer.speed,
                        RepaintBoundary(
                          child: CustomPaint(
                            painter: _PreviewPainter(
                              sky,
                              layer,
                              m.ink,
                              m.accent,
                              _hovered,
                              highContrast: m.highContrast,
                            ),
                          ),
                        ),
                      ),
                  ],
                ),
              ),
            );
            return Stack(
              clipBehavior: Clip.hardEdge,
              children: [
                Positioned.fill(
                  child: IgnorePointer(
                    child: ClipRect(
                      child: _reduced
                          ? skyBackdrop
                          : Hero(
                              tag: kCosmosHeroTag,
                              flightShuttleBuilder: cosmosHeroFlightShuttle,
                              placeholderBuilder: (_, size, _) =>
                                  SizedBox.fromSize(size: size),
                              child: CosmosHeroSurface(
                                data: sky,
                                ink: m.ink,
                                accent: m.accent,
                                highContrast: m.highContrast,
                                pose: kCosmosPreviewPose,
                                hover: _hovered,
                                parallaxShift: _shift,
                              ),
                            ),
                    ),
                  ),
                ),
                PositionedDirectional(
                  start: pad,
                  bottom: pad,
                  child: _PreviewOverlayFade(
                    child: ConstrainedBox(
                      constraints: BoxConstraints(
                        maxWidth: maxWidth,
                        maxHeight: math.max(0, bounds.maxHeight - pad * 2),
                      ),
                      child: FittedBox(
                        fit: BoxFit.scaleDown,
                        alignment: AlignmentDirectional.bottomStart,
                        child: SizedBox(
                          width: maxWidth,
                          child: ColoredBox(
                            color: m.highContrast
                                ? kCosmosBackdropColor
                                : Colors.transparent,
                            child: Column(
                              mainAxisSize: MainAxisSize.min,
                              crossAxisAlignment: CrossAxisAlignment.start,
                              children: [
                                if (count != null) ...[
                                  Text(
                                    s.historyCosmosLit.toUpperCase(),
                                    style: m.type(
                                      12,
                                      color: m.muted,
                                      weight: FontWeight.w600,
                                      tracking: .1,
                                      height: 20 / 12,
                                    ),
                                  ),
                                  const SizedBox(height: 5),
                                  FittedBox(
                                    fit: BoxFit.scaleDown,
                                    child: Text.rich(
                                      TextSpan(
                                        children: [
                                          TextSpan(
                                            text: format.format(count),
                                            style: m.type(
                                              small
                                                  ? 36
                                                  : compact
                                                  ? 56
                                                  : 72,
                                              height: 1,
                                              weight: FontWeight.w200,
                                              tracking: -.03,
                                              tabular: true,
                                            ),
                                          ),
                                          if (lit)
                                            TextSpan(
                                              text:
                                                  '/${format.format(map.length)}',
                                              style: m.type(
                                                small ? 18 : 28,
                                                color: m.muted,
                                                height: 1,
                                                weight: FontWeight.w200,
                                                tabular: true,
                                              ),
                                            ),
                                        ],
                                      ),
                                      maxLines: 1,
                                    ),
                                  ),
                                  SizedBox(height: compact ? 10 : 20),
                                ],
                                if (!small || count == null)
                                  Text(
                                    top == null
                                        ? s.historyTrackMap
                                        : s.historyStarsNote(top.title),
                                    maxLines: 4,
                                    overflow: TextOverflow.ellipsis,
                                    style: m.type(
                                      compact ? 17 : 20,
                                      weight: FontWeight.w300,
                                      color: m.secondary,
                                      height: 1.35,
                                    ),
                                  ),
                              ],
                            ),
                          ),
                        ),
                      ),
                    ),
                  ),
                ),
              ],
            );
          },
        ),
      ),
    );
  }

  bool _hovered = false;

  // Only four translations change while scrolling. Repaint boundaries keep
  // all glyphs and the individual star diameters out of the per-frame loop.
  Widget _drifting(double speed, Widget child) {
    return ValueListenableBuilder<double>(
      valueListenable: _shift,
      child: child,
      builder: (context, distance, child) => Transform.translate(
        offset: Offset(-distance * speed, 0),
        child: child,
      ),
    );
  }
}

enum _Layer {
  dust(.10),
  stars(.28);

  const _Layer(this.speed);
  final double speed;
}

class _PreviewPainter extends CustomPainter {
  const _PreviewPainter(
    this.data,
    this.layer,
    this.ink,
    this.accent,
    this.hover, {
    this.highContrast = false,
    this.pose = kCosmosPreviewPose,
    this.parallaxShift,
    this.staticShift = 0,
  }) : super(repaint: parallaxShift);

  final CosmosPreviewData data;
  final _Layer? layer;
  final Color ink, accent;
  final bool hover;
  final bool highContrast;
  final CosmosCameraPose pose;
  final ValueListenable<double>? parallaxShift;
  final double staticShift;

  @override
  void paint(Canvas canvas, Size size) {
    if (size.isEmpty) return;
    final paint = Paint();
    final baseAlpha = highContrast ? .52 : .28;
    final shift = layer == null ? (parallaxShift?.value ?? staticShift) : 0.0;

    final camera = CosmosCamera()..applyPose(pose);
    final projection = camera.project(CosmosViewport(size, shift: pose.shift));

    if (layer == null || layer == _Layer.dust) {
      if (shift != 0) {
        canvas.save();
        canvas.translate(-shift * _Layer.dust.speed, 0);
      }
      drawCosmosGuideRings(
        canvas,
        projection,
        ink,
        highContrast: highContrast,
      );
      if (layer == null) {
        for (final star in data.stars) {
          if (star.ratio > 0) continue;
          final projected = projection((x: star.x, y: star.y, z: star.z));
          if (projected == null) continue;
          final fog = cosmosStarFog(projected.depth);
          final color = ink.withValues(alpha: baseAlpha * fog);
          final r = cosmosStarRadius(star.plays, projected.depth);
          canvas.drawCircle(projected.point, r, paint..color = color);
        }
      }
      if (shift != 0) canvas.restore();
    }

    if (layer == null) {
      if (shift != 0) {
        canvas.save();
        canvas.translate(-shift * _Layer.stars.speed, 0);
      }
      for (final star in data.stars) {
        if (star.ratio <= 0) continue;
        final projected = projection((x: star.x, y: star.y, z: star.z));
        if (projected == null) continue;
        final fog = cosmosStarFog(projected.depth);
        final color = hover && star.ratio > .55
            ? accent
            : ink.withValues(alpha: baseAlpha * fog);
        final r = cosmosStarRadius(star.plays, projected.depth);
        canvas.drawCircle(projected.point, r, paint..color = color);
      }
      if (shift != 0) canvas.restore();
      return;
    }

    for (final star in data.stars) {
      final lit = star.ratio > 0;
      if (lit != (layer == _Layer.stars)) continue;
      final projected = projection((x: star.x, y: star.y, z: star.z));
      if (projected == null) continue;
      final fog = cosmosStarFog(projected.depth);
      final color = hover && star.ratio > .55
          ? accent
          : ink.withValues(alpha: baseAlpha * fog);
      final r = cosmosStarRadius(star.plays, projected.depth);
      canvas.drawCircle(projected.point, r, paint..color = color);
    }
  }

  @override
  bool shouldRepaint(_PreviewPainter old) =>
      old.data != data ||
      old.layer != layer ||
      old.ink != ink ||
      old.accent != accent ||
      old.highContrast != highContrast ||
      old.pose != pose ||
      old.parallaxShift != parallaxShift ||
      old.staticShift != staticShift ||
      (layer != _Layer.dust && old.hover != hover);
}

/// Fades the Cosmos preview tile overlay text out LAST when pushing to Cosmos
/// and settles it back smoothly as the Hero card returns on pop.
class _PreviewOverlayFade extends StatelessWidget {
  const _PreviewOverlayFade({required this.child});

  final Widget child;

  @override
  Widget build(BuildContext context) {
    final secondary = ModalRoute.of(context)?.secondaryAnimation;
    if (secondary == null) return child;
    return AnimatedBuilder(
      animation: secondary,
      child: child,
      builder: (context, child) {
        final t = secondary.value;
        final opacity = t <= 0.0
            ? 1.0
            : (1.0 -
                    HistoryMetro.exit.transform(
                      ((t - 0.30) / 0.38).clamp(0.0, 1.0),
                    ))
                .clamp(0.0, 1.0);
        return Opacity(opacity: opacity, child: child);
      },
    );
  }
}
