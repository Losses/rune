part of 'history_charts.dart';

int? _sectorIndex(String id) => switch (id) {
  'acoustic' || 'organic' || 'world_0' || 'S02' => 0,
  'electronic' || 'synthetic' || 'world_1' || 'S03' => 1,
  'ambient' || 'atmospheric' || 'world_2' || 'S01' => 2,
  'energetic' || 'driving' || 'world_3' || 'S05' => 3,
  'melancholic' || 'intimate' || 'world_4' || 'S04' => 4,
  'eclectic' || 'experimental' || 'world_5' || 'S06' => 5,
  _ => null,
};

/// Localized names for the sectors shared with Cosmos. Preserve future IDs.
String historyWorldName(BuildContext context, String sectorId) {
  final s = S.of(context);
  return switch (_sectorIndex(sectorId)) {
    0 => s.historyWorldAcoustic.toLowerCase(),
    1 => s.historyWorldElectronic.toLowerCase(),
    2 => s.historyWorldAmbient.toLowerCase(),
    3 => s.historyWorldKinetic.toLowerCase(),
    4 => s.historyWorldIndie.toLowerCase(),
    5 => s.historyWorldOrchestral.toLowerCase(),
    _ => sectorId.isEmpty ? s.historyOther : sectorId,
  };
}

/// The biggest increase in share of mapped plays. A half point threshold
/// prevents tiny movements from being called out as a change.
({String id, double points})? historyWorldGain(
  List<HistorySoundWorldShare> current,
  Map<String, double> previous,
) {
  if (previous.isEmpty) return null;
  ({String id, double points})? best;
  for (final world in current) {
    final change = world.sharePct - (previous[world.sectorId] ?? 0);
    if (change > (best?.points ?? .5)) {
      best = (id: world.sectorId, points: change);
    }
  }
  return best;
}

/// Stable hues shared by the overview, the entity drawer and the map.
Color historyWorldColor(BuildContext context, String sectorId) {
  const palette = [
    Color(0xffc4920a),
    Color(0xff4a62d8),
    Color(0xff0fa3b1),
    Color(0xffe0662a),
    Color(0xffb04c9e),
    Color(0xff6aa22a),
  ];
  final index = _sectorIndex(sectorId);
  return index == null ? FluentTheme.of(context).accentColor : palette[index];
}

/// Each time slice sums to 100% of the mapped plays, independent of volume.
/// The explicit percentages are available to pointer, keyboard and AT users.
class HistorySoundBands extends StatelessWidget {
  const HistorySoundBands({
    super.key,
    required this.timeline,
    required this.worlds,
    this.range,
    this.height = 230,
  });

  final List<HistorySoundWorldTimeBucket> timeline;
  final List<HistorySoundWorldShare> worlds;
  final double height;
  final HistoryDateRange? range;

  // Reports omit buckets without classified plays. Keep their place on the
  // time axis and make the gap inspectable without inventing a distribution.
  List<HistorySoundWorldTimeBucket> _calendarSlices() {
    if (timeline.isEmpty) return timeline;
    final daily = timeline.first.bucketLabel.length == 10;
    DateTime? parse(String label) =>
        parseCalendarDateUtc(daily ? label : '$label-01');
    final start =
        parseCalendarDateUtc(range?.startDate) ??
        parse(timeline.first.bucketLabel);
    final end =
        parseCalendarDateUtc(range?.endDate) ??
        parse(timeline.last.bucketLabel);
    if (start == null || end == null || end.isBefore(start)) return timeline;
    final count = daily
        ? end.difference(start).inDays + 1
        : (end.year - start.year) * 12 + end.month - start.month + 1;
    // Do not expand a malformed or centuries-long range.
    if (count <= timeline.length || count > (daily ? 31 : 1440)) {
      return timeline;
    }
    final buckets = {for (final b in timeline) b.bucketLabel: b};
    return List.generate(count, (index) {
      final key = daily
          ? formatLocalDate(start.add(Duration(days: index)))
          : formatLocalDate(
              DateTime.utc(start.year, start.month + index),
            ).substring(0, 7);
      return buckets[key] ??
          HistorySoundWorldTimeBucket(bucketLabel: key, sectors: const []);
    });
  }

  @override
  Widget build(BuildContext context) {
    final s = S.of(context);
    if (worlds.isEmpty) return Text(s.historyNoWorlds);
    final slices = timeline.isEmpty
        ? [
            HistorySoundWorldTimeBucket(
              bucketLabel: s.historySoundWorlds,
              sectors: worlds,
            ),
          ]
        : _calendarSlices();
    final locale = verifiedHistoryDateLocale(context);
    final daily = slices.first.bucketLabel.length == 10;
    final first = slices.first.bucketLabel;
    final last = slices.last.bucketLabel;
    final sameYear =
        first.length >= 4 && last.startsWith(first.substring(0, 4));
    final sameMonth =
        first.length >= 7 && last.startsWith(first.substring(0, 7));
    final full = daily ? DateFormat.yMMMEd(locale) : DateFormat.yMMMM(locale);
    final axis = daily
        ? sameMonth
              ? DateFormat.d(locale)
              : DateFormat.Md(locale)
        : sameYear
        ? DateFormat.MMM(locale)
        : DateFormat.yMMM(locale);
    final dates = [
      for (final slice in slices)
        parseCalendarDateUtc(
          daily ? slice.bucketLabel : '${slice.bucketLabel}-01',
        ),
    ];
    String label(int index, DateFormat formatter) {
      final date = dates[index];
      return date == null ? slices[index].bucketLabel : formatter.format(date);
    }

    final keys = {
      for (final w in worlds) w.sectorId,
      for (final slice in slices)
        for (final w in slice.sectors) w.sectorId,
    }.toList();
    final bounds = List.generate(keys.length + 1, (_) => <double>[]);
    for (final slice in slices) {
      final values = {for (final w in slice.sectors) w.sectorId: w.plays};
      final total = math.max(
        1,
        values.values.fold<int>(0, (n, plays) => n + plays),
      );
      var sum = 0;
      bounds[0].add(0);
      for (var i = 0; i < keys.length; i++) {
        sum += values[keys[i]] ?? 0;
        bounds[i + 1].add(sum / total);
      }
    }
    final ink = _Ink(context);
    final colors = [for (final key in keys) historyWorldColor(context, key)];
    // Only a few ticks fit. Keep those dates formatted as the cursor moves.
    final ticks = <int, String>{};
    String tick(int i) => ticks.putIfAbsent(i, () => label(i, axis));
    return HistoryPlot(
      label: s.historySoundWorlds,
      count: slices.length,
      height: height,
      hitTest: (p, size) => size.width <= 0
          ? null
          : (p.dx * slices.length / size.width).floor().clamp(
              0,
              slices.length - 1,
            ),
      describe: (i) => [
        label(i, full),
        if (slices[i].sectors.isEmpty) s.historyNoWorlds,
        for (final world in slices[i].sectors)
          '${historyWorldName(context, world.sectorId)} ${formatPercent(world.sharePct)}',
      ].join(' · '),
      painter: (cursor) => _BandPainter(
        ink,
        bounds,
        colors,
        tick,
        cursor,
        daily && sameMonth
            ? 24
            : sameYear && !daily
            ? 38
            : 78,
      ),
    );
  }
}

class _BandPainter extends CustomPainter {
  const _BandPainter(
    this.ink,
    this.bounds,
    this.colors,
    this.tick,
    this.cursor,
    this.tickWidth,
  );
  final _Ink ink;
  final List<List<double>> bounds;
  final List<Color> colors;
  final String Function(int) tick;
  final int? cursor;
  final double tickWidth;

  @override
  void paint(Canvas canvas, Size size) {
    if (size.isEmpty) return;
    final h = math.max(0.0, size.height - 24 * ink.scale);
    final count = bounds.first.length;
    final step = size.width / count;
    final brush = Paint();
    // Identical x control points on every boundary keep adjacent bands
    // monotone and prevent overshoot or gaps between them.
    for (var first = 0; first < count;) {
      if (bounds.last[first] == 0) {
        canvas.drawRect(
          Rect.fromLTWH(first * step, 0, step, h),
          brush
            ..style = PaintingStyle.fill
            ..color = ink.grid,
        );
        first++;
        continue;
      }
      var last = first;
      while (last + 1 < count && bounds.last[last + 1] > 0) {
        last++;
      }
      for (var r = 0; r < colors.length; r++) {
        final upper = bounds[r], lower = bounds[r + 1];
        final path = Path()
          ..moveTo(first * step, h * upper[first])
          ..lineTo((first + .5) * step, h * upper[first]);
        for (var i = first + 1; i <= last; i++) {
          final x = i * step;
          final y = h * upper[i];
          path.cubicTo(x, h * upper[i - 1], x, y, x + step / 2, y);
        }
        path
          ..lineTo((last + 1) * step, h * upper[last])
          ..lineTo((last + 1) * step, h * lower[last])
          ..lineTo((last + .5) * step, h * lower[last]);
        for (var i = last - 1; i >= first; i--) {
          final x = (i + 1) * step;
          final y = h * lower[i];
          path.cubicTo(x, h * lower[i + 1], x, y, x - step / 2, y);
        }
        path
          ..lineTo(first * step, h * lower[first])
          ..close();
        canvas.drawPath(
          path,
          brush
            ..style = PaintingStyle.fill
            ..color = colors[r],
        );
        if (ink.highContrast) {
          canvas.drawPath(
            path,
            brush
              ..style = PaintingStyle.stroke
              ..strokeWidth = 1
              ..color = ink.foreground,
          );
        }
      }
      first = last + 1;
    }
    if (cursor != null) {
      canvas.drawRect(
        Rect.fromLTWH(step * cursor!, 0, step, h),
        brush
          ..style = PaintingStyle.stroke
          ..color = ink.foreground
          ..strokeWidth = 2,
      );
    }
    final width = math.min(size.width, tickWidth * ink.scale);
    final every = math.max(1, (width / step).ceil());
    double? previous;
    for (var i = 0; i < count; i += every) {
      final x = ((i + .5) * step).clamp(width / 2, size.width - width / 2);
      if (previous != null && x - previous < width - .01) continue;
      ink.label(canvas, tick(i), Offset(x, h + 12 * ink.scale), width);
      previous = x;
    }
  }

  @override
  bool shouldRepaint(_BandPainter old) =>
      old.bounds != bounds || old.ink != ink || old.cursor != cursor;
}
