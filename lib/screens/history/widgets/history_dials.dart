part of 'history_charts.dart';

/// Clockwise 24-hour listening profile. The inner wedges select an hour,
/// while a daypart's label or outer arc selects its busiest hour.
class HistoryHourDial extends StatelessWidget {
  const HistoryHourDial({
    super.key,
    required this.hourlyPlays,
    this.selected,
    this.onSelected,
    this.height = 300,
  });

  final List<int> hourlyPlays;
  final int? selected;
  final ValueChanged<int>? onSelected;
  final double height;

  @override
  Widget build(BuildContext context) {
    final s = S.of(context);
    final counts = List.generate(
      24,
      (i) => math.max(0, hourlyPlays.elementAtOrNull(i) ?? 0),
    );
    final clampedSelected = selected?.clamp(0, 23);
    final current =
        clampedSelected ?? counts.indexOf(counts.reduce(math.max));
    final ink = _Ink(context);
    final total = math.max(1, counts.fold<int>(0, (n, v) => n + v));
    // Match the intervals from the player's build_dayparts query. A tie
    // picks the earliest hour, including a completely silent daypart.
    final names = [
      s.historyLateNight,
      s.historyMorning,
      s.historyAfternoon,
      s.historyEvening,
      s.historyNight,
    ];
    const edges = [0, 5, 12, 17, 21, 24];
    final periods = <_ClockPeriod>[];
    for (final (index, name) in names.indexed) {
      final start = edges[index];
      final end = edges[index + 1];
      var peak = start;
      var plays = 0;
      for (var hour = start; hour < end; hour++) {
        if (counts[hour] > counts[peak]) peak = hour;
        plays += counts[hour];
      }
      periods.add((
        name: name,
        start: start,
        end: end,
        peak: peak,
        share: '${(100 * plays / total).round()}%',
      ));
    }
    _ClockPeriod periodAt(int hour) => periods.firstWhere((p) => hour < p.end);
    return HistoryPlot(
      label: s.historyClock,
      height: height,
      count: 24,
      initial: current,
      selected: clampedSelected,
      onSelected: onSelected,
      describe: (i) {
        final period = periodAt(i);
        return '${formatHourLabel(i)} · ${s.historyPlaysCount(counts[i])} · ${period.name} ${period.share}';
      },
      hitTest: (point, size) {
        final geometry = _ClockGeometry(size, ink.scale);
        final delta = point - geometry.center;
        if (delta.distance < geometry.inner) return null;
        final hour = _dialIndex(delta, 24);
        if (delta.distance < geometry.ringStart - 2) return hour;
        if (delta.distance < geometry.radius) return periodAt(hour).peak;
        if (!geometry.full) return null;
        for (final period in periods) {
          if (geometry.label(period).rect.contains(point)) return period.peak;
        }
        if (delta.distance <= geometry.radius + 50 * ink.scale) {
          return periodAt(hour).peak;
        }
        return null;
      },
      painter: (cursor) => _ClockPainter(
        counts,
        periods,
        ink,
        cursor ?? current,
        s.historyPlaysCount(counts[cursor ?? current]),
      ),
    );
  }
}

typedef _ClockPeriod = ({
  String name,
  int start,
  int end,
  int peak,
  String share,
});

/// Use the same dimensions for painting and hit testing. When an enlarged
/// caption would take space from the hour wedges, leave it in the readout.
class _ClockGeometry {
  _ClockGeometry(this.size, this.scale) {
    center = size.center(Offset.zero);
    full = size.width >= 344 * scale && size.height >= 260 * scale;
    final big = size.shortestSide >= 440 * scale;
    percentSize = (big ? 22 : 18) * scale;
    radius = full
        ? math
              .min(
                size.width / 2 - (big ? 78 : 66) * scale,
                size.height / 2 - (big ? 44 : 36) * scale,
              )
              .floorToDouble()
        : math.max(0, size.shortestSide / 2 - 2);
    ringStart = radius - math.min((big ? 10.0 : 8.0) * scale, radius * .10);
    numbers = radius >= 84 * scale;
    outer = ringStart - (numbers ? 22 * scale : 3);
    // On small full dials, leave the bottom corners of the localized
    // play count inside the center, clear of even the shortest hour bars.
    inner = math.min(
      outer * (full ? .60 : .52),
      math.max((full ? 36.0 : 30.0) * scale, (radius * .24).roundToDouble()),
    );
  }

  final Size size;
  final double scale;
  late final bool full;
  late final bool numbers;
  late final Offset center;
  late final double radius;
  late final double ringStart;
  late final double outer;
  late final double inner;
  late final double percentSize;

  static double angle(num hour) => hour * _tau / 24 - math.pi / 2;

  Offset at(double distance, int hour) =>
      center + Offset.fromDirection(angle(hour), distance);

  ({Rect rect, double align}) label(_ClockPeriod period) {
    final a = angle((period.start + period.end) / 2);
    final anchor = center + Offset.fromDirection(a, radius + 12 * scale);
    final align = math.cos(a) > .35
        ? 0.0
        : math.cos(a) < -.35
        ? 1.0
        : .5;
    final down = math.sin(a);
    final width = math.min(
      94 * scale,
      align == 0
          ? size.width - anchor.dx
          : align == 1
          ? anchor.dx
          : size.width / 2,
    );
    final height = percentSize + 15 * scale;
    final top =
        anchor.dy -
        height *
            (down > .35
                ? 0
                : down < -.35
                ? 1
                : .5);
    return (
      rect: Rect.fromLTWH(
        anchor.dx - width * align,
        top.clamp(0.0, size.height - height),
        width,
        height,
      ),
      align: align,
    );
  }
}

class _ClockPainter extends CustomPainter {
  const _ClockPainter(
    this.values,
    this.periods,
    this.ink,
    this.selected,
    this.subtitle,
  );

  final List<int> values;
  final List<_ClockPeriod> periods;
  final _Ink ink;
  final int selected;
  final String subtitle;

  @override
  void paint(Canvas canvas, Size size) {
    if (size.shortestSide < 18) return;
    final g = _ClockGeometry(size, ink.scale);
    final m = ink.metro;
    final track = m.highContrast ? m.hairline : m.tile;
    final bar = m.bar;
    final pen = Paint()..style = PaintingStyle.stroke;
    void arc(
      double from,
      double to,
      int hour,
      int length,
      double gap,
      Color color,
    ) {
      if (to <= from) return;
      canvas.drawArc(
        Rect.fromCircle(center: g.center, radius: (from + to) / 2),
        _ClockGeometry.angle(hour) + gap,
        _tau * length / 24 - 2 * gap,
        false,
        pen
          ..strokeWidth = to - from
          ..color = color,
      );
    }

    final peak = math.max(1, values.reduce(math.max));
    final gap = math.min(.065, 1.5 / g.inner);
    final span = g.outer - g.inner;
    final minBar = math.min(2.0, span);
    for (final (hour, count) in values.indexed) {
      arc(g.inner, g.outer, hour, 1, gap, track);
      if (count > 0) {
        final radius = g.inner + minBar + (span - minBar) * count / peak;
        arc(g.inner, radius, hour, 1, gap, hour == selected ? m.accent : bar);
      } else if (hour == selected) {
        // Preserve the empty track while showing the current keyboard cursor.
        arc(g.outer - minBar, g.outer, hour, 1, gap, m.accent);
      }
    }
    for (final period in periods) {
      final active = period.start <= selected && selected < period.end;
      arc(
        g.ringStart,
        g.radius,
        period.start,
        period.end - period.start,
        math.min(.10, 2.5 / g.radius),
        active ? m.accent : bar,
      );
      if (g.numbers) {
        ink.label(
          canvas,
          period.start.toString().padLeft(2, '0'),
          g.at(g.ringStart - 12 * ink.scale, period.start),
          28 * ink.scale,
          color: m.muted,
          fontSize: 11,
        );
      }
      if (g.full) {
        final box = g.label(period);
        final nameColor = active ? m.accent : m.muted;
        void draw(String text, double top, TextStyle style) {
          final painter = TextPainter(
            text: TextSpan(text: text, style: style),
            textDirection: ink.direction,
            maxLines: 1,
            ellipsis: '…',
          )..layout(maxWidth: box.rect.width);
          painter.paint(
            canvas,
            Offset(
              box.rect.left + (box.rect.width - painter.width) * box.align,
              top,
            ),
          );
          painter.dispose();
        }

        draw(
          period.name.toLowerCase(),
          box.rect.top,
          m.type(12 * ink.scale, height: 1, color: nameColor),
        );
        draw(
          period.share,
          box.rect.top + 14 * ink.scale,
          m.type(
            g.percentSize,
            height: 1,
            weight: FontWeight.w200,
            tabular: true,
          ),
        );
      }
    }
    final hasDetail = g.full && g.inner >= 30 * ink.scale;
    final font = hasDetail
        ? (g.inner * .36 / ink.scale).clamp(14.0, 26.0)
        : (g.inner * .47 / ink.scale).clamp(10.0, 25.0);
    ink.label(
      canvas,
      formatHourLabel(selected),
      g.center - Offset(0, hasDetail ? 7 * ink.scale : 0),
      g.inner * 1.91,
      color: m.ink,
      fontSize: font,
      weight: FontWeight.w300,
    );
    if (hasDetail) {
      ink.label(
        canvas,
        subtitle,
        g.center + Offset(0, (font / 2 + 4) * ink.scale),
        g.inner * 1.68,
        fontSize: math.min(11, g.inner * .26 / ink.scale),
        color: m.muted,
      );
    }
  }

  @override
  bool shouldRepaint(_ClockPainter old) =>
      old.ink != ink ||
      old.selected != selected ||
      old.subtitle != subtitle ||
      old.values != values ||
      old.periods != periods;
}

String _stopwatch(int seconds) =>
    '${seconds ~/ 60}:${(seconds % 60).toString().padLeft(2, '0')}';

/// Distribution of skips in five-second bins. The final bin includes *all*
/// later skips. The hand shows the actual median, capped only for drawing.
class HistorySkipDial extends StatelessWidget {
  const HistorySkipDial({
    super.key,
    required this.skipRoute,
    required this.medianSkipMs,
    this.height = 300,
  });

  final List<int> skipRoute;
  final int medianSkipMs;
  final double height;

  @override
  Widget build(BuildContext context) {
    final s = S.of(context);
    if (skipRoute.every((v) => v == 0)) return Text(s.historyNoSkips);
    final counts = List.filled(36, 0);
    for (final (bin, count) in skipRoute.indexed) {
      counts[math.min(35, bin)] += count;
    }
    final ink = _Ink(context);
    final peak = counts.indexOf(counts.reduce(math.max));
    return HistoryPlot(
      label: s.historySkipPositions,
      height: height,
      count: 36,
      initial: peak,
      describe: (i) {
        final end = i == 35 ? '+' : '–${_stopwatch(i * 5 + 5)}';
        return '${_stopwatch(i * 5)}$end · ${s.historySkippedCount(counts[i])} · ${s.historyMedianSkip} ${historySpokenDuration(context, medianSkipMs)}';
      },
      hitTest: (point, size) {
        final delta = point - size.center(Offset.zero);
        final radius = size.shortestSide / 2;
        if (delta.distance > radius || delta.distance < radius * .22) {
          return null;
        }
        return _dialIndex(delta, 36);
      },
      painter: (cursor) => _SkipPainter(
        counts,
        ink,
        cursor ?? peak,
        _stopwatch(medianSkipMs ~/ 1000),
        medianMs: medianSkipMs,
      ),
    );
  }
}

const _tau = 2 * math.pi;

int _dialIndex(Offset delta, int count) =>
    (((delta.direction + math.pi / 2) % _tau) * count / _tau).floor() % count;

class _SkipPainter extends CustomPainter {
  const _SkipPainter(
    this.values,
    this.ink,
    this.selected,
    this.centerLabel, {
    required this.medianMs,
  });
  final List<int> values;
  final _Ink ink;
  final int selected;
  final String centerLabel;
  final int medianMs;

  @override
  void paint(Canvas canvas, Size size) {
    if (size.shortestSide < 12) return;
    final center = size.center(Offset.zero);
    final outer = size.shortestSide / 2;
    final showLabels = outer > 68 * ink.scale;
    final bezel = outer - (showLabels ? 34 * ink.scale : 2);
    final band = math.min(8.0, bezel * .08);
    final limit = bezel - band - 3;
    final inner = limit * .36;
    final step = _tau / values.length;
    final maxValue = math.max(1, values.reduce(math.max));
    final brush = Paint()..style = PaintingStyle.stroke;
    double angle(num position) => step * position - math.pi / 2;
    Offset at(double radius, num position) =>
        center + Offset.fromDirection(angle(position), radius);
    void arc(double from, double to, double a, double length, Color color) {
      if (to <= from) return;
      canvas.drawArc(
        Rect.fromCircle(center: center, radius: (from + to) / 2),
        a,
        length,
        false,
        brush
          ..color = color
          ..strokeWidth = to - from,
      );
    }

    for (var i = 0; i < values.length; i++) {
      final start = angle(i) + step * .06;
      final hi = i == selected;
      arc(inner, limit, start, step * .88, ink.grid);
      final value = (values[i] / maxValue).clamp(0.0, 1.0);
      arc(
        inner,
        inner + (limit - inner) * value,
        start,
        step * .88,
        hi ? ink.accent : ink.muted,
      );
      if (hi) {
        arc(limit - 2, limit, start, step * .88, ink.foreground);
      }
      canvas.drawLine(
        at(bezel - (i % 6 == 0 ? band : band / 2), i),
        at(bezel, i),
        brush
          ..strokeWidth = 1
          ..color = ink.secondary,
      );

      if (showLabels && i % 6 == 0) {
        ink.label(
          canvas,
          _stopwatch(i * 5),
          at(bezel + 18 * ink.scale, i),
          55 * ink.scale,
          fontSize: 11,
        );
      }
    }
    final pos = (medianMs / 5000).clamp(0, 35.98);
    canvas.drawLine(
      at(inner, pos),
      at(bezel + 1, pos),
      brush
        ..strokeWidth = 2
        ..color = ink.foreground,
    );
    ink.label(
      canvas,
      centerLabel,
      center,
      inner * 2,
      fontSize: (inner * .55).clamp(11, 28),
      weight: FontWeight.w600,
      color: ink.foreground,
    );
  }

  @override
  bool shouldRepaint(_SkipPainter old) =>
      old.ink != ink ||
      old.selected != selected ||
      old.centerLabel != centerLabel ||
      old.values != values ||
      old.medianMs != medianMs;
}
