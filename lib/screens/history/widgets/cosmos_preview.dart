import 'dart:async';
import 'dart:math' as math;

import 'package:fluent_ui/fluent_ui.dart';
import 'package:intl/intl.dart' show NumberFormat;
import 'package:provider/provider.dart';

import '../../../bindings/bindings.dart';
import '../../../providers/history_scope.dart';
import '../../../providers/request_capabilities.dart';
import '../../../utils/api/history/cosmos_library.dart';
import '../../../utils/history/history_formatters.dart';
import '../../../utils/l10n.dart';
import '../../../widgets/visualizer/visualizer_dark_theme.dart';
import '../cosmos/cosmos_map.dart';
import 'history_charts.dart';
import 'history_metro.dart';
import 'history_raw_widgets.dart'
    show HistoryStageLayoutScope, HistoryEntrance;

/// Deep-space charcoal backdrop shared by the Cosmos preview tile and page.
const Color kCosmosBackdropColor = Color(0xFF0E1015);

/// Shared [Hero] tag connecting the overview preview tile and the full page.
const Object kCosmosHeroTag = 'history_cosmos_hero';

/// GPU-accelerated Hero shuttle that smoothly expands the dark Cosmos backdrop
/// and rotates the starfield into place at 60fps.
Widget cosmosHeroFlightShuttle(
  BuildContext flightContext,
  Animation<double> animation,
  HeroFlightDirection flightDirection,
  BuildContext fromHeroContext,
  BuildContext toHeroContext,
) {
  final curved = CurvedAnimation(
    parent: animation,
    curve: Curves.easeOutCubic,
    reverseCurve: Curves.easeInCubic,
  );
  final angleTween = Tween<double>(
    begin: flightDirection == HeroFlightDirection.push ? -0.14 : 0.14,
    end: 0.0,
  );
  final scaleTween = Tween<double>(
    begin: flightDirection == HeroFlightDirection.push ? 0.92 : 1.06,
    end: 1.0,
  );
  final source = flightDirection == HeroFlightDirection.push
      ? fromHeroContext.widget
      : toHeroContext.widget;
  final inner = source is Hero ? source.child : source;
  return ClipRect(
    child: ColoredBox(
      color: kCosmosBackdropColor,
      child: RepaintBoundary(
        child: AnimatedBuilder(
          animation: curved,
          child: inner,
          builder: (context, child) {
            final t = curved.value;
            final angle = angleTween.transform(t);
            final scale = scaleTween.transform(t);
            return Transform(
              alignment: Alignment.center,
              transform: Matrix4.identity()
                ..rotateZ(angle)
                ..scaleByDouble(scale, scale, 1.0, 1.0),
              child: child,
            );
          },
        ),
      ),
    ),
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
  _PreviewData? _map;
  final _labels = <String, TextPainter>{};
  int _requested = 0;
  int? _generation;
  bool _loaded = false;
  bool _available = false;
  bool _scheduled = false;
  bool _reduced = false;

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
    final generation = context
        .watch<HistoryScopeProvider?>()
        ?.libraryGeneration;
    final available = libraryRequestAvailable(
      context,
      (p) => p.cosmosInitRequest,
      listen: true,
    );
    if (_generation != generation || _available != available) {
      _generation = generation;
      _available = available;
      _reset();
    }
    _scheduleFrame();
  }

  @override
  void didUpdateWidget(HistoryCosmosPreview oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (widget.scope != oldWidget.scope ||
        widget.todayLocalDate != oldWidget.todayLocalDate ||
        widget.library != oldWidget.library) {
      _reset();
      _scheduleFrame();
    }
  }

  void _reset() {
    _requested++;
    _loaded = false;
    _map = null;
    _brightest = null;
    _lit = 0;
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
      final map = _PreviewData.decode(response);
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
    for (final painter in _labels.values) {
      painter.dispose();
    }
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
    final sky = map ?? _PreviewData.fromChart(widget.tracks);
    final labels = {
      for (final id in sky.worlds.keys)
        id: (
          _labels.putIfAbsent(id, () => TextPainter(maxLines: 1))
            ..text = TextSpan(
              text: historyWorldName(context, id),
              style: m.type(
                15,
                color: m.ink.withValues(alpha: m.highContrast ? 1 : .82),
              ),
            )
            ..textDirection = Directionality.of(context)
            ..textScaler = MediaQuery.textScalerOf(context)
            ..layout(),
          historyWorldColor(context, id, role: HistoryWorldRole.dataMark),
        ),
    };
    return Semantics(
      label: summary,
      excludeSemantics: true,
      child: MouseRegion(
        onEnter: (_) => setState(() => _hovered = true),
        onExit: (_) => setState(() => _hovered = false),
        child: LayoutBuilder(
          builder: (context, bounds) {
            final small = bounds.maxWidth < 245 || bounds.maxHeight < 175;
            const bleed = 0.0;
            final pad = small ? 8.0 : 20.0;
            final maxWidth = (bounds.maxWidth - pad * 2).clamp(1.0, 360.0);
            final compact = small || bounds.maxHeight < 660;
            final skyBackdrop = ColoredBox(
              color: kCosmosBackdropColor,
              child: RepaintBoundary(
                child: HistoryEntrance(
                  key: ObjectKey(map),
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
                                labels,
                                bleed,
                                m.ink,
                                m.accent,
                                _hovered,
                              ),
                            ),
                          ),
                        ),
                    ],
                  ),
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
                              child: skyBackdrop,
                            ),
                    ),
                  ),
                ),
                PositionedDirectional(
                  start: pad,
                  bottom: pad,
                  child: _drifting(
                    -.06,
                    ConstrainedBox(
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
  stars(.28),
  names(.55);

  const _Layer(this.speed);
  final double speed;
}

typedef _Star = ({double x, double z, double ratio});

class _PreviewData {
  const _PreviewData(this.length, this.worlds, this.stars);

  final int length;
  final Map<String, Offset> worlds;
  final List<_Star> stars;

  static _PreviewData decode(CosmosInitResponse response) {
    final map = CosmosMap.decode(response, interactive: false);
    final max = math.max(1, response.maxPlays);
    final sums = <String, Offset>{};
    final counts = <String, int>{};
    final stars = <_Star>[];
    for (final index in map.sample) {
      final p = map.position(index);
      final ratio = (map.plays(index) / max).clamp(0.0, 1.0);
      stars.add((x: p.x, z: p.z, ratio: ratio));
      final sector = map.world(index);
      if (ratio > 0 && sector != null) {
        sums[sector] = (sums[sector] ?? Offset.zero) + Offset(p.x, p.z);
        counts[sector] = (counts[sector] ?? 0) + 1;
      }
    }
    return _PreviewData(response.totalTracks, {
      for (final entry in sums.entries)
        entry.key: entry.value / counts[entry.key]!.toDouble(),
    }, stars);
  }

  // Only known ranked tracks are lit until the projection arrives.
  factory _PreviewData.fromChart(List<HistoryTrackChartEntry> tracks) {
    final peak = math.max(1, tracks.firstOrNull?.plays ?? 0);
    return _PreviewData(0, const {}, [
      for (final (i, track) in tracks.indexed)
        (
          x: math.cos(i * 2.4) * .46,
          z: math.sin(i * 2.4) * .6,
          ratio: track.plays / peak,
        ),
    ]);
  }
}

class _PreviewPainter extends CustomPainter {
  const _PreviewPainter(
    this.data,
    this.layer,
    this.labels,
    this.bleed,
    this.ink,
    this.accent,
    this.hover,
  );
  final _PreviewData data;
  final _Layer layer;
  final Map<String, (TextPainter, Color)> labels;
  final double bleed;
  final Color ink, accent;
  final bool hover;

  @override
  void paint(Canvas canvas, Size size) {
    if (size.isEmpty) return;
    final width = size.width - bleed * 2;
    final center = Offset(size.width / 2, size.height * .48);
    final paint = Paint();
    final dust = ink.withValues(alpha: .16);
    final base = ink.withValues(alpha: .6);
    Offset project(double x, double z) =>
        center +
        Offset(x * width * (bleed > 0 ? 1.7 : 1) * .44, z * size.height * .40);
    if (layer == _Layer.names) {
      if (width < 300 || size.height < 210) return;
      final placed = <Rect>[];
      for (final entry in data.worlds.entries) {
        final (text, color) = labels[entry.key]!;
        final at = project(entry.value.dx, entry.value.dy);
        final rect = Rect.fromLTWH(
          at.dx - 3,
          at.dy - text.height / 2,
          text.width + 16,
          text.height,
        );
        if (placed.any((r) => r.overlaps(rect))) continue;
        placed.add(rect.inflate(4));
        canvas.drawRect(
          Rect.fromCenter(center: at, width: 6, height: 6),
          paint..color = color,
        );
        text.paint(canvas, at + Offset(12, -text.height / 2));
      }
      return;
    }
    if (layer == _Layer.dust) {
      int seed = 7;
      double next() => (seed = seed * 16807 % 2147483647) / 2147483647;
      paint.color = dust;
      for (int i = 0; i < 320; i++) {
        canvas.drawCircle(
          Offset(next() * size.width, next() * size.height),
          .4 + next() * .7,
          paint,
        );
      }
    }
    for (final star in data.stars) {
      final lit = star.ratio > 0;
      if (lit != (layer == _Layer.stars)) continue;
      final color = !lit
          ? dust
          : star.ratio > .55
          ? hover
                ? ink
                : accent
          : base;
      canvas.drawCircle(
        project(star.x, star.z),
        lit ? 1 + star.ratio * 4.2 : .9,
        paint..color = color,
      );
    }
  }

  @override
  bool shouldRepaint(_PreviewPainter old) =>
      old.data != data ||
      old.layer != layer ||
      old.ink != ink ||
      old.accent != accent ||
      old.bleed != bleed ||
      layer == _Layer.names && old.labels != labels ||
      layer == _Layer.stars && old.hover != hover;
}
