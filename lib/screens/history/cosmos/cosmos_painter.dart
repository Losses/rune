part of 'cosmos_sky.dart';

typedef _Hit = ({int index, bool stop});

/// Sparse positions are retained for pointer picking. Large catalogs batch
/// their dim stars by fog and radius, using a linked list per bin so memory
/// remains linear in the sample size even when the camera zooms very close.
class _SkyBuffers {
  _SkyBuffers(int count)
    : positions = Float32List((count + _extra) * 2),
      indices = Uint32List(count + _extra),
      links = Int32List(count),
      batch = Float32List(2 * count);

  static const _extra = CosmosRoute.radius * 2 + 10;
  static const _radii = 13, _fogs = 10;
  final Float32List positions, batch;
  final Uint32List indices;
  final Int32List links;
  final heads = Int32List(_radii * _fogs);
  final stops = <int, Offset>{};
  int count = 0;

  void reset() {
    heads.fillRange(0, heads.length, -1);
    count = 0;
    stops.clear();
  }

  void record(int index, Offset point) {
    positions[2 * count] = point.dx;
    positions[2 * count + 1] = point.dy;
    indices[count++] = index;
  }

  void group(double radius, double fog) {
    final r = ((radius - .85) * (_radii - 1) / 2.26).round().clamp(
      0,
      _radii - 1,
    );
    final f = ((fog - .18) * (_fogs - 1) / .82).round().clamp(0, _fogs - 1);
    final group = f * _radii + r;
    links[count - 1] = heads[group];
    heads[group] = count - 1;
  }

  void draw(Canvas canvas, Color color, double alpha) {
    final paint = Paint()..strokeCap = StrokeCap.round;
    for (var i = 0; i < heads.length; i++) {
      if (heads[i] < 0) continue;
      var n = 0;
      for (var j = heads[i]; j >= 0; j = links[j]) {
        batch[n++] = positions[2 * j];
        batch[n++] = positions[2 * j + 1];
      }
      paint
        ..color = color.withValues(
          alpha: alpha * (.18 + (i ~/ _radii) * .82 / (_fogs - 1)),
        )
        ..strokeWidth = 2 * (.85 + (i % _radii) * 2.26 / (_radii - 1));
      canvas.drawRawPoints(
        PointMode.points,
        Float32List.sublistView(batch, 0, n),
        paint,
      );
    }
  }

  _Hit? pick(Offset p) {
    var closest = 16.0 * 16;
    _Hit? result;
    for (final entry in stops.entries) {
      final d = (p - entry.value).distanceSquared;
      if (d < closest) {
        closest = d;
        result = (index: entry.key, stop: true);
      }
    }
    if (result != null) return result;
    closest = 15.0 * 15;
    for (var i = 0; i < count; i++) {
      final dx = positions[2 * i] - p.dx, dy = positions[2 * i + 1] - p.dy;
      final d = dx * dx + dy * dy;
      if (d < closest) {
        closest = d;
        result = (index: indices[i], stop: false);
      }
    }
    return result;
  }
}

/// Each label owns one reusable paragraph. Slots are relative to the visible
/// route window so traversing a long playlist cannot grow the cache.
class _LabelCache {
  final _items = <Object, TextPainter>{};

  TextPainter layout(
    Object key,
    String text,
    TextDirection direction,
    TextScaler scaler,
    TextStyle style,
    double width,
  ) {
    final painter = _items.putIfAbsent(
      key,
      () => TextPainter(maxLines: 1, ellipsis: '…'),
    );
    final previous = painter.text;
    if (previous is! TextSpan ||
        previous.text != text ||
        previous.style != style) {
      painter.text = TextSpan(text: text, style: style);
    }
    return painter
      ..textDirection = direction
      ..textScaler = scaler
      ..layout(maxWidth: width);
  }

  void dispose() {
    for (final painter in _items.values) {
      painter.dispose();
    }
  }
}

/// Default orbital guide rings shared by the Cosmos preview, Hero flight
/// shuttle, and full [CosmosSky].
const List<(double, double)> kCosmosDefaultGuideRings = [
  (.38, .12),
  (.72, .095),
  (1.06, .075),
];

final List<double> _cosmosBrightness = List<double>.generate(
  66,
  (n) => .95 + 1.35 * math.log(1 + n) / math.log(66),
);

final List<CosmosPosition> _cosmosOrbit = List<CosmosPosition>.generate(73, (
  i,
) {
  final a = i * math.pi / 36;
  return (x: math.cos(a), y: 0, z: math.sin(a));
});

/// Logarithmic star radius shared by preview, Hero shuttle, and [CosmosSky].
double cosmosStarRadius(int plays, double depth) => math.max(
  .85,
  _cosmosBrightness[math.min(math.max(0, plays), 65)] *
      math.min(1.35, 2.2 / depth),
);

/// Exponential depth fog factor shared by preview, Hero shuttle, and [CosmosSky].
double cosmosStarFog(double depth) =>
    math.max(.18, math.exp(-.42 * math.max(0.0, depth - 1.1)));

/// Draws 3D orbital guide rings through [project] using the shared ring mesh.
void drawCosmosGuideRings(
  Canvas canvas,
  CosmosProjection project,
  Color ink, {
  List<(double, double)> rings = kCosmosDefaultGuideRings,
  bool highContrast = false,
  Paint? stroke,
}) {
  final paint = (stroke ?? Paint())
    ..style = PaintingStyle.stroke
    ..strokeWidth = 1;
  for (final (r, opacity) in rings) {
    final path = Path();
    var started = false;
    for (final p in _cosmosOrbit) {
      final at = project(p * r)?.point;
      if (at == null) {
        started = false;
      } else if (started) {
        path.lineTo(at.dx, at.dy);
      } else {
        started = true;
        path.moveTo(at.dx, at.dy);
      }
    }
    canvas.drawPath(
      path,
      paint
        // Guide rings must stay behind the route, even when the system
        // maps all the secondary text brushes to the primary foreground.
        ..color = ink.withValues(alpha: highContrast ? .24 : opacity),
    );
  }
}

class _SkyPainter extends CustomPainter {
  _SkyPainter(this.state, this.m, this.direction, this.scaler, this.months)
    : lineReveal = state.widget.lineReveal.clamp(0.0, 1.0),
      overlayOpacity = state.widget.overlayOpacity.clamp(0.0, 1.0),
      highlightBlend = state.widget.highlightBlend.clamp(0.0, 1.0),
      flightPose = state.widget.flightPose,
      railWidthOverride = state.widget.railWidthOverride,
      parallaxShift = state.widget.parallaxShift,
      super(repaint: state._frame);

  final CosmosSkyState state;
  final HistoryMetro m;
  final TextDirection direction;
  final TextScaler scaler;
  final List<({String short, String full})> months;
  final double lineReveal;
  final double overlayOpacity;
  final double highlightBlend;
  final CosmosCameraPose? flightPose;
  final double? railWidthOverride;
  final double parallaxShift;
  final _boxes = CosmosLabelBounds();
  final _stroke = Paint()..style = PaintingStyle.stroke;
  final _fill = Paint();
  late Size _size;
  late CosmosProjection _project;
  Offset? _hoverPoint;
  CosmosSky get sky => state.widget;
  _SkyBuffers get buffers => state._buffers;
  Color get _routeAccent => sky.journey ? m.down : m.accent;

  @override
  void paint(Canvas canvas, Size size) {
    if (size.isEmpty) return;
    state._advanceScene();
    _size = size;
    if (flightPose case final override?) {
      final camera = CosmosCamera()..applyPose(override);
      _project = camera.project(CosmosViewport(size, shift: override.shift));
    } else {
      _project = state._camera.project(state._view);
    }
    _hoverPoint = null;
    _boxes.clear();
    buffers.reset();
    final effectiveRailWidth = railWidthOverride ?? sky.railWidth;
    canvas.save();
    // Leave the rail clear without painting over the native window material.
    canvas.clipRect(
      Rect.fromLTWH(
        0,
        0,
        math.max(0, size.width - effectiveRailWidth),
        size.height,
      ),
    );
    if (parallaxShift != 0.0) {
      canvas.save();
      canvas.translate(-parallaxShift * 0.10, 0);
      _grid(canvas);
      canvas.restore();
    } else {
      _grid(canvas);
    }
    final route = state._route;
    final seed = _project(state._position(sky.selected))?.point;
    if (route != null && lineReveal > 0.0) {
      _path(canvas, route);
    } else if (route == null && seed != null && lineReveal > 0.0) {
      for (final (i, index) in sky.nearby.take(6).indexed) {
        final start = i * 0.07;
        const span = 0.62;
        final seg = Curves.easeOutCubic.transform(
          ((lineReveal - start) / span).clamp(0.0, 1.0),
        );
        if (seg <= 0.0) continue;
        final to = _project(state._position(index));
        if (to == null) continue;
        final alphaScale = math.min(1.0, seg * 1.4);
        final end = seg >= 1.0 ? to.point : Offset.lerp(seed, to.point, seg)!;
        _line(
          canvas,
          seed,
          end,
          (i == 0 ? m.accent : m.ink).withValues(
            alpha:
                (m.highContrast
                    ? .85
                    : i == 0
                    ? .58
                    : .16) *
                alphaScale,
          ),
          i == 0 ? 1.2 : .8,
        );
      }
    }
    _stars(canvas, route);
    if (overlayOpacity > 0.0) {
      _reserveHud(size);
      if (seed != null && (route == null || sky.inspecting)) {
        _beacon(canvas, seed, active: true, route: false);
      }
      if (route == null && seed != null) {
        _label(
          canvas,
          'title',
          sky.title?.toUpperCase(),
          seed,
          leader: m.ink.withValues(alpha: .34 * overlayOpacity),
        );
      }
      if (_hoverPoint case final at?) {
        _label(canvas, 'hover', state._hoverLabel, at, gap: 14);
      }
      if (route != null) _waypoints(canvas, route);
      for (final anchor in state._anchors.entries) {
        final at = _project(anchor.value)?.point;
        if (at == null || !(Offset.zero & size).deflate(18).contains(at)) {
          continue;
        }
        final color = m.faint.withValues(alpha: m.faint.a * overlayOpacity);
        _line(canvas, at - const Offset(4, 0), at + const Offset(4, 0), color);
        _line(canvas, at - const Offset(0, 4), at + const Offset(0, 4), color);
        _label(canvas, anchor.key, anchor.key.toUpperCase(), at, gap: 8);
      }
    }
    canvas.restore();
  }

  void _line(
    Canvas canvas,
    Offset a,
    Offset b,
    Color color, [
    double width = 1,
  ]) {
    canvas.drawLine(
      a,
      b,
      _stroke
        ..color = color
        ..strokeWidth = width * (m.highContrast ? 1.4 : 1),
    );
  }

  void _grid(Canvas canvas) {
    if (sky.lens == CosmosLens.mood) {
      for (final end in const <CosmosPosition>[
        (x: 1.08, y: 0, z: 0),
        (x: 0, y: .95, z: 0),
        (x: 0, y: 0, z: 1.08),
      ]) {
        final a = _project(end), b = _project(end * (-1));
        if (a != null && b != null) {
          _line(canvas, a.point, b.point, m.hairline);
        }
      }
      return;
    }
    final rings = switch (sky.lens) {
      CosmosLens.time => const [
        (.24, .14),
        (.43, .13),
        (.62, .12),
        (.81, .11),
        (.96, .10),
      ],
      CosmosLens.instruments => const [(.48, .10), (.98, .06)],
      _ => kCosmosDefaultGuideRings,
    };
    drawCosmosGuideRings(
      canvas,
      _project,
      m.ink,
      rings: rings,
      highContrast: m.highContrast,
      stroke: _stroke,
    );
  }

  Path _partialPath(Path source, double progress) {
    if (progress >= 1.0) return source;
    final out = Path();
    if (progress <= 0.0) return out;
    final metrics = source.computeMetrics().toList(growable: false);
    final total = metrics.fold<double>(0.0, (sum, metric) => sum + metric.length);
    var remaining = total * progress;
    for (final metric in metrics) {
      if (remaining <= 0) break;
      final take = math.min(metric.length, remaining);
      if (take > 0) {
        out.addPath(metric.extractPath(0, take), Offset.zero);
        remaining -= take;
      }
    }
    return out;
  }

  void _path(Canvas canvas, CosmosRoute route) {
    if (route.stops.length < 2 || lineReveal <= 0.0) return;
    final path = Path();
    var started = false;
    void add(Offset? at) {
      if (at == null) {
        started = false;
      } else if (started) {
        path.lineTo(at.dx, at.dy);
      } else {
        started = true;
        path.moveTo(at.dx, at.dy);
      }
    }

    for (final sample in route.samples) {
      add(_project(sample)?.point);
    }
    canvas.drawPath(
      _partialPath(path, lineReveal),
      _stroke
        ..strokeWidth = 1.1 * (m.highContrast ? 1.4 : 1)
        ..color = _routeAccent.withValues(
          alpha: (m.highContrast ? .9 : .44) * lineReveal,
        ),
    );

    // Slide a one-stop window over the same spline. On the final leg both
    // its length and opacity decrease, and the arrow disappears first.
    final from = state._cursor.position;
    final length = route.highlightLength(from);
    if (length <= .01) return;
    path.reset();
    started = false;
    const steps = CosmosRoute.highlightSteps;
    Offset? mid, next;
    for (var i = 0; i <= steps; i++) {
      final at = _project(route.highlightAt(from, i))?.point;
      add(at);
      if (i == steps ~/ 2) mid = at;
      if (i == steps ~/ 2 + 1) next = at;
    }
    canvas.drawPath(
      _partialPath(path, lineReveal),
      _stroke
        ..strokeWidth = 1.8 * (m.highContrast ? 1.4 : 1)
        ..color = m.ink.withValues(
          alpha: .94 * math.min(1.0, length * 4) * math.min(1.0, lineReveal * 1.4),
        ),
    );
    if (length > .35 && lineReveal > .35 && mid != null && next != null) {
      final center = (mid + next) * .5;
      final arrowAlpha = ((lineReveal - .35) / .65).clamp(0.0, 1.0);
      canvas.save();
      canvas.translate(center.dx, center.dy);
      canvas.rotate((next - mid).direction);
      canvas.drawPath(
        Path()
          ..moveTo(-4, -3.5)
          ..lineTo(2.5, 0)
          ..lineTo(-4, 3.5),
        _stroke
          ..color = m.ink.withValues(alpha: .95 * arrowAlpha)
          ..strokeWidth = 1.6,
      );
      canvas.restore();
    }
  }

  void _stars(Canvas canvas, CosmosRoute? route) {
    final map = sky.map;
    final routeActive = route != null;
    final bright = routeActive
        ? state._window!.stars
        : <int>{sky.selected, ...sky.nearby};
    final ink = m.ink;
    final previewAlpha = m.highContrast ? .52 : .28;
    final skyAlpha = m.highContrast
        ? (routeActive ? .32 : .52)
        : (routeActive ? .14 : .28);
    final alpha = previewAlpha + (skyAlpha - previewAlpha) * highlightBlend;
    final inHeroLanding =
        parallaxShift.abs() > 1e-3 ||
        (highlightBlend == 0.0 && lineReveal == 0.0 && overlayOpacity == 0.0);
    final batch = map.sample.length > 1024 && !inHeroLanding;
    final bounds = (Offset.zero & _size).inflate(18);
    final hovered = state._hover;
    double hoverRadius = 0;
    double shiftFor(int index) =>
        parallaxShift == 0.0
            ? 0.0
            : -parallaxShift * (map.plays(index) > 0 ? 0.28 : 0.10);
    void star(int index, bool highlight) {
      final p = _project(state._position(index));
      if (p == null) return;
      final dx = shiftFor(index);
      final point = dx == 0.0 ? p.point : Offset(p.point.dx + dx, p.point.dy);
      if (!bounds.contains(point)) return;
      buffers.record(index, point);
      final baseR = cosmosStarRadius(map.plays(index), p.depth);
      final fog = cosmosStarFog(p.depth);
      var r = baseR;
      if (highlight && highlightBlend > 0.0) {
        final seed = sky.selected == index;
        final targetR = routeActive
            ? baseR
            : (seed ? 4.2 : math.max(2.0, baseR + .5));
        r = baseR + (targetR - baseR) * highlightBlend;
        final baseOpacity = alpha * fog;
        final targetOpacity = routeActive
            ? .92
            : seed
            ? 1.0
            : .88;
        final opacity =
            baseOpacity + (targetOpacity - baseOpacity) * highlightBlend;
        canvas.drawCircle(
          point,
          r,
          _fill..color = m.ink.withValues(alpha: opacity),
        );
      } else if (batch) {
        buffers.group(r, fog);
      } else {
        canvas.drawCircle(
          point,
          r,
          _fill..color = ink.withValues(alpha: alpha * fog),
        );
      }
      if (hovered != null && !hovered.stop && hovered.index == index) {
        _hoverPoint = point;
        hoverRadius = r + 5;
      }
    }

    // All unselected dots share one color. Compositing translucent pixels
    // of that color is order-independent; only highlights need a later pass.
    final hideUnanalyzed = map.analyzed > 0;
    for (final i in map.sample) {
      if (hideUnanalyzed && map.world(i) == null) continue;
      if (!bright.contains(i)) star(i, false);
    }
    if (batch) buffers.draw(canvas, ink, alpha);
    for (final i in bright) {
      if (hideUnanalyzed && map.world(i) == null) continue;
      star(i, true);
    }
    if (_hoverPoint case final at? when overlayOpacity > 0.0) {
      canvas.drawCircle(
        at,
        hoverRadius,
        _stroke
          ..strokeWidth = 1
          ..color = m.ink.withValues(alpha: m.ink.a * overlayOpacity),
      );
    }
  }

  void _beacon(
    Canvas canvas,
    Offset at, {
    required bool active,
    required bool route,
    bool moving = false,
  }) {
    final accent = route ? _routeAccent : m.accent;
    final oa = overlayOpacity;
    if (active) {
      // Focus travels with the selected recording or route stop. Keep the
      // viewport edges clear, including when opening the map by keyboard.
      canvas.drawCircle(
        at,
        route ? 16 : 20,
        _stroke
          ..strokeWidth = state._showFocus ? 2 : 1
          ..color = m.ink.withValues(
            alpha: (state._showFocus ? m.ink.a : (route ? .28 : .18)) * oa,
          ),
      );
    }
    if (active && !moving) {
      for (final axis in const [
        Offset(1, 0),
        Offset(-1, 0),
        Offset(0, 1),
        Offset(0, -1),
      ]) {
        _line(
          canvas,
          at + axis * (route ? 13 : 16),
          at + axis * (route ? 20 : 25),
          (route ? m.ink : m.ink.withValues(alpha: .45)).withValues(
            alpha: (route ? m.ink.a : .45) * oa,
          ),
        );
      }
    }
    final r = active ? 8.0 : 6.5;
    if (route) {
      canvas.drawCircle(
        at,
        r,
        _fill..color = m.plate.withValues(alpha: m.plate.a * oa),
      );
    }
    canvas.drawCircle(
      at,
      r,
      _stroke
        ..strokeWidth = active ? (route ? 1.6 : 1.3) : 1
        ..color = active
            ? accent.withValues(alpha: accent.a * oa)
            : accent.withValues(alpha: .72 * oa),
    );
    final d = route ? (active ? 3.5 : 2.4) : 4.0;
    canvas.drawPath(
      Path()
        ..moveTo(at.dx, at.dy - d)
        ..lineTo(at.dx + d, at.dy)
        ..lineTo(at.dx, at.dy + d)
        ..lineTo(at.dx - d, at.dy)
        ..close(),
      _fill
        ..color = active
            ? m.ink.withValues(alpha: m.ink.a * oa)
            : accent.withValues(alpha: accent.a * oa),
    );
    _boxes.add(
      Rect.fromCircle(center: at, radius: active ? (route ? 22 : 26) : 9),
    );
  }

  String _stopLabel(int i) {
    if (i < months.length) return months[i].short;
    return (i + 1).toString().padLeft(2, '0');
  }

  void _waypoints(Canvas canvas, CosmosRoute route) {
    if (route.stops.isEmpty) return;
    final bounds = (Offset.zero & _size).inflate(22);
    final moving = state._cursor.moving;
    for (final (j, p) in route.stops.indexed) {
      final point = _project(p)?.point;
      if (point == null || !bounds.contains(point)) continue;
      final i = route.indices[j];
      buffers.stops[i] = point;
      if (moving || i != sky.stop) {
        _beacon(canvas, point, active: false, route: true);
      }
    }
    if (moving) {
      final at = _project(route.at(state._cursor.position))?.point;
      if (at != null) {
        _beacon(canvas, at, active: true, route: true, moving: true);
      }
    } else if (buffers.stops[sky.stop] case final point?) {
      _beacon(canvas, point, active: true, route: true);
      final prefix = _stopLabel(sky.stop);
      final name = sky.title?.toUpperCase() ?? '';
      final title = sky.stop < months.length
          ? months[sky.stop].full
          : name.startsWith(prefix)
          ? name
          : '$prefix  $name';
      _label(
        canvas,
        'title',
        title,
        point,
        leader: _routeAccent.withValues(alpha: _routeAccent.a * overlayOpacity),
      );
    }
    for (final entry in buffers.stops.entries) {
      if (moving || entry.key != sky.stop) {
        _label(
          canvas,
          entry.key - route.start,
          _stopLabel(entry.key),
          entry.value,
          gap: 11,
        );
      }
    }
  }

  void _reserveHud(Size size) {
    final w = size.width, h = size.height;
    final inset = sky.hudInset;
    final top = sky.topInset;
    final bottom = sky.bottomInset;
    final usableH = math.max(0.0, h - top - bottom);
    final short = usableH < scaler.scale(18) * 11 || w - inset < 200;
    final idWidth = math.min(
      462.0,
      short
          ? state._labels
                    .layout(
                      'identity',
                      sky.title ?? '',
                      direction,
                      scaler,
                      m.type(18),
                      w,
                    )
                    .width +
                24
          : w * .62,
    );
    final barWidth = math.min(
      w,
      short
          ? 64.0
          : sky.stops.isEmpty
          ? 224.0
          : 416.0,
    );
    if (inset > 0) _boxes.add(Rect.fromLTWH(w - inset, 0, inset, h));
    if (top > 0) _boxes.add(Rect.fromLTWH(0, 0, w, top));
    if (bottom > 0) _boxes.add(Rect.fromLTWH(0, h - bottom, w, bottom));
    if (w >= 170 && usableH >= scaler.scale(18) * 2.5) {
      _boxes.add(
        Rect.fromLTWH(
          0,
          top,
          idWidth,
          short
              ? math.max(60.0, scaler.scale(18) * 1.3 + 18)
              : math.min(175, usableH * .35),
        ),
      );
    }
    _boxes.add(Rect.fromLTWH(0, h - bottom - (short ? 64 : 84), barWidth, 84));
  }

  void _label(
    Canvas canvas,
    Object slot,
    String? text,
    Offset at, {
    Color? leader,
    double gap = 12,
  }) {
    if (text == null ||
        text.isEmpty ||
        _size.width < 120 ||
        _size.height < 100) {
      return;
    }
    final hover = slot == 'hover';
    final heading = leader != null;
    final compact = slot is int;
    final baseColor = heading || hover
        ? m.ink
        : compact
        ? m.secondary
        : m.muted;
    final oa = overlayOpacity;
    final color = baseColor.withValues(alpha: baseColor.a * oa);
    final shadowColor = m.plate.withValues(alpha: m.plate.a * oa);
    final style = m
        .type(
          heading
              ? 10.5
              : hover
              ? 11
              : 9,
          color: color,
          weight: hover ? FontWeight.w400 : FontWeight.w600,
          height: 1.15,
        )
        .copyWith(
          shadows: [
            Shadow(blurRadius: 3.2, color: shadowColor),
            Shadow(blurRadius: 2, color: shadowColor),
          ],
        );
    final painter = state._labels.layout(
      slot,
      text,
      direction,
      scaler,
      style,
      math.min(340.0, _size.width * .45),
    );
    final w = painter.width, h = painter.height;
    final margin = (Offset.zero & _size).deflate(16);
    for (var i = 0; i < (heading ? 4 : 8); i++) {
      final x = heading
          ? (i < 2 ? 46.0 : -46.0 - w)
          : switch (i) {
              0 || 4 || 5 => gap,
              2 || 3 => -w / 2,
              _ => -gap - w,
            };
      final baseline = heading
          ? (i.isEven ? -18.0 : 24.0)
          : switch (i) {
              0 || 1 => 4.0,
              2 => -gap - 2,
              4 || 6 => -gap,
              _ => gap + h,
            };
      final pos = at + Offset(x, baseline - h);
      final box = Rect.fromLTWH(pos.dx - 5, pos.dy - 3, w + 10, h + 6);
      if (!margin.contains(box.topLeft) ||
          !margin.contains(box.bottomRight) ||
          _boxes.overlaps(box)) {
        continue;
      }
      _boxes.add(box);
      if (leader != null && lineReveal > 0.0) {
        final sign = i < 2 ? 1.0 : -1.0;
        final y = i.isEven ? -22.0 : 20.0;
        final leaderPath = Path()
          ..moveTo(at.dx + sign * 14, at.dy + (i.isEven ? -12 : 12))
          ..lineTo(at.dx + sign * 24, at.dy + y)
          ..lineTo(at.dx + sign * 42, at.dy + y);
        canvas.drawPath(
          _partialPath(leaderPath, lineReveal),
          _stroke
            ..color = leader.withValues(
              alpha: leader.a * math.min(1.0, lineReveal * 1.4),
            )
            ..strokeWidth = 1,
        );
      }
      painter.paint(canvas, pos);
      return;
    }
  }

  @override
  bool shouldRepaint(_SkyPainter oldDelegate) {
    return !identical(oldDelegate.state, state) ||
        oldDelegate.m != m ||
        oldDelegate.direction != direction ||
        oldDelegate.scaler != scaler ||
        oldDelegate.months != months ||
        oldDelegate.lineReveal != lineReveal ||
        oldDelegate.overlayOpacity != overlayOpacity ||
        oldDelegate.highlightBlend != highlightBlend ||
        oldDelegate.flightPose != flightPose ||
        oldDelegate.railWidthOverride != railWidthOverride ||
        oldDelegate.parallaxShift != parallaxShift;
  }
}
