import 'dart:math' as math;

import 'package:fluent_ui/fluent_ui.dart';
import 'package:material_symbols_icons/symbols.dart';

import '../../../bindings/bindings.dart';
import '../../../utils/l10n.dart';
import '../widgets/history_charts.dart';
import '../widgets/history_metro.dart';
import '../widgets/history_raw_widgets.dart';
import 'history_detail_widgets.dart';

/// Median release year weighted by plays. [years] is chronological and
/// contains only years with plays. The upper middle play breaks an even tie.
int historyMedianReleaseIndex(List<HistoryReleaseYearBucket> years) {
  var offset = years.fold<int>(0, (n, year) => n + year.plays) ~/ 2;
  for (var i = 0; i < years.length; i++) {
    offset -= years[i].plays;
    if (offset < 0) return i;
  }
  return 0;
}

/// A chronological strip of release years with the selected year's albums.
/// Arrow keys move between populated years, skipping empty decades.
class HistoryReleaseShelf extends StatefulWidget {
  const HistoryReleaseShelf({super.key, required this.years});

  final List<HistoryReleaseYearBucket> years;

  @override
  State<HistoryReleaseShelf> createState() => _HistoryReleaseShelfState();
}

class _HistoryReleaseShelfState extends State<HistoryReleaseShelf> {
  late int _median;
  late int _selected;
  int? _pickedYear;
  late int _peak;
  late int _start;
  late int _span;
  late List<int> _priority;

  @override
  void initState() {
    super.initState();
    _setYears();
  }

  @override
  void didUpdateWidget(HistoryReleaseShelf oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (widget.years != oldWidget.years) _setYears();
  }

  void _setYears() {
    final years = widget.years;
    _median = historyMedianReleaseIndex(years);
    final picked = _pickedYear == null
        ? -1
        : years.indexWhere((year) => year.releaseYear == _pickedYear);
    _selected = picked < 0 ? _median : picked;
    if (picked < 0) _pickedYear = null;
    _priority = List<int>.generate(years.length, (index) => index)
      ..sort((a, b) => years[b].plays.compareTo(years[a].plays));
    _peak = math.max(1, years[_priority.first].plays);
    _start = years.first.releaseYear ~/ 10 * 10;
    _span = years.last.releaseYear - _start + 1;
  }

  int _nearest(double fraction) {
    final year = _start + fraction * _span - .5;
    final years = widget.years;
    var lo = 0;
    var hi = years.length - 1;
    while (lo < hi) {
      final mid = (lo + hi) ~/ 2;
      if (years[mid].releaseYear < year) {
        lo = mid + 1;
      } else {
        hi = mid;
      }
    }
    if (lo == 0) return 0;
    return year - years[lo - 1].releaseYear < years[lo].releaseYear - year
        ? lo - 1
        : lo;
  }

  void _open(int index) => setState(() {
    _selected = index;
    _pickedYear = widget.years[index].releaseYear;
  });

  @override
  Widget build(BuildContext context) {
    final s = S.of(context);
    final m = HistoryMetro.of(context);
    final years = widget.years;
    final selected = years[_selected];
    final scale = MediaQuery.textScalerOf(context).scale(14) / 14;
    final height = HistoryStageLayoutScope.of(context).chartHeight + 60;
    String describe(int index) {
      final year = years[index];
      return [
        '${year.releaseYear}',
        s.historyPlaysCount(year.plays),
        s.historyUniqueTracksCount(year.uniqueTracks),
        for (final album in year.albums) album.name,
      ].join(', ');
    }

    Widget step(bool next) {
      final i = (_selected + (next ? 1 : -1)) % years.length;
      final label =
          '${next ? s.nextYear : s.previousYear}, ${years[i].releaseYear}';
      return HistoryAction(
        label: label,
        tooltip: label,
        onPressed: () => _open(i),
        child: SizedBox.square(
          dimension: 44,
          child: Icon(
            next ? Symbols.expand_more : Symbols.expand_less,
            size: 22,
          ),
        ),
      );
    }

    return Column(
      mainAxisSize: MainAxisSize.min,
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        DetailHeadline(
          value: '${years[_median].releaseYear}',
          label: s.historyMedianYear,
        ),
        const SizedBox(height: 30),
        if (years.length > 1)
          HistoryPlot(
            count: years.length,
            initial: _selected,
            height: math.min(height, math.max(120, _span * 30 * scale)),
            label: s.historyChooseYear,
            describe: describe,
            hitTest: (point, size) {
              if (size.height <= 0) return null;
              final margin = math.min(40 * scale, size.width * .56);
              final width = math.min(14.0, size.width * .16);
              if (point.dx < margin || point.dx > margin + width) {
                final labels = _layoutShelfLabels(
                  years: years,
                  priority: _priority,
                  start: _start,
                  span: _span,
                  peak: _peak,
                  median: _median,
                  scale: scale,
                  size: size,
                );
                for (final entry in labels) {
                  if (entry.bounds.contains(point)) return entry.index;
                }
              }
              return _nearest(point.dy / size.height);
            },
            onSelected: _open,
            painter: (cursor) => _ShelfPainter(
              years: years,
              priority: _priority,
              start: _start,
              span: _span,
              peak: _peak,
              median: _median,
              selected: _selected,
              cursor: cursor,
              style: m.type(14),
              scale: scale,
              direction: Directionality.of(context),
              foreground: m.ink,
              muted: m.muted,
              accent: m.accent,
            ),
          ),
        Wrap(
          crossAxisAlignment: WrapCrossAlignment.center,
          spacing: 4,
          children: [
            if (years.length > 1) step(false),
            Semantics(
              liveRegion: true,
              label: describe(_selected),
              excludeSemantics: true,
              child: Text(
                '${selected.releaseYear}, ${s.historyPlaysCount(selected.plays)}',
                style: m.type(14, weight: FontWeight.w600),
              ),
            ),
            if (years.length > 1) step(true),
          ],
        ),
        Text(
          s.historyUniqueTracksCount(selected.uniqueTracks),
          style: m.type(12, color: m.muted),
        ),
        HistoryEntrance(
          key: ValueKey(selected.releaseYear),
          child: Column(
            mainAxisSize: MainAxisSize.min,
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              for (final album in selected.albums)
                DetailEntry(
                  kind: HistoryEntityKindSignal.album,
                  entityKey: album.key,
                  title: album.name,
                  artist: '',
                  detail: historyDuration(context, album.listenedMs),
                  value: s.historyPlaysCount(album.plays),
                ),
            ],
          ),
        ),
      ],
    );
  }
}

List<({int index, Rect bounds, double fontSize})> _layoutShelfLabels({
  required List<HistoryReleaseYearBucket> years,
  required List<int> priority,
  required int start,
  required int span,
  required int peak,
  required int median,
  required double scale,
  required Size size,
}) {
  final step = size.height / span;
  double y(int year) => (year - start + .5) * step;
  final occupied = <Rect>[];
  final placed = <({int index, Rect bounds, double fontSize})>[];
  // Static priority: median year first, then descending play count.
  // Never depends on hovered cursor or selection so labels never jump.
  for (final index in [median, ...priority]) {
    final item = years[index];
    final center = y(item.releaseYear);
    final fontSize = (12.0 + 8.0 * math.sqrt(item.plays / peak)) * scale;
    final height = math.min(size.height, fontSize * 1.0 + 1.0);
    final top = (center - height / 2).clamp(0.0, size.height - height);
    final bounds = Rect.fromLTWH(0, top, size.width, height);
    if (occupied.any((rect) => rect.overlaps(bounds))) continue;
    occupied.add(bounds);
    placed.add((index: index, bounds: bounds, fontSize: fontSize));
  }
  return placed;
}

class _ShelfPainter extends CustomPainter {
  const _ShelfPainter({
    required this.years,
    required this.priority,
    required this.start,
    required this.span,
    required this.peak,
    required this.median,
    required this.selected,
    required this.cursor,
    required this.style,
    required this.scale,
    required this.direction,
    required this.foreground,
    required this.muted,
    required this.accent,
  });

  final List<HistoryReleaseYearBucket> years;
  final List<int> priority;
  final int start;
  final int span;
  final int peak;
  final int median;
  final int selected;
  final int? cursor;
  final TextStyle style;
  final double scale;
  final TextDirection direction;
  final Color foreground;
  final Color muted;
  final Color accent;

  @override
  void paint(Canvas canvas, Size size) {
    if (size.isEmpty) return;
    final step = size.height / span;
    final cellHeight = math.max(1.0, step - 1.0);
    final highlighted = cursor ?? selected;
    final margin = math.min(40 * scale, size.width * .56);
    final width = math.min(14.0, size.width * .16);
    final left = margin + width + 18;
    final room = math.max(0.0, size.width - left);
    final ink = Paint();
    final decadeMaxWidth = math.max(0.0, margin - 2);
    final decadeFontSize = math.min(12.0 * scale, decadeMaxWidth / 2.7);
    double lastDecadeBottom = -double.infinity;
    var yearIdx = 0;

    // Draw every calendar year as a discrete cell with 1px gap and fixed decade ticks.
    for (var q = 0; q < span; q++) {
      final year = start + q;
      HistoryReleaseYearBucket? bucket;
      int? bucketIndex;
      if (yearIdx < years.length && years[yearIdx].releaseYear == year) {
        bucket = years[yearIdx];
        bucketIndex = yearIdx;
        yearIdx++;
      }
      final lit = bucketIndex != null && bucketIndex == highlighted;
      final Color cellColor;
      if (lit) {
        cellColor = accent;
      } else if (bucket != null) {
        cellColor = foreground.withValues(
          alpha: .14 + .86 * math.pow(bucket.plays / peak, .6),
        );
      } else {
        cellColor = foreground.withValues(alpha: .08);
      }
      canvas.drawRect(
        Rect.fromLTWH(margin, q * step, width, cellHeight),
        ink..color = cellColor,
      );

      if (year % 10 == 0 && decadeMaxWidth >= decadeFontSize) {
        final painter = TextPainter(
          text: TextSpan(
            text: '$year',
            style: style.copyWith(
              color: muted,
              fontSize: decadeFontSize,
              fontWeight: FontWeight.w400,
              fontFeatures: const [FontFeature.tabularFigures()],
              height: 1.0,
            ),
          ),
          textDirection: direction,
          maxLines: 1,
        )..layout(maxWidth: decadeMaxWidth);
        final top = (q * step)
            .clamp(0.0, math.max(0.0, size.height - painter.height))
            .toDouble();
        if (top >= lastDecadeBottom + 1.0) {
          painter.paint(canvas, Offset(0, top));
          lastDecadeBottom = top + painter.height;
        }
        painter.dispose();
      }
    }

    final labels = _layoutShelfLabels(
      years: years,
      priority: priority,
      start: start,
      span: span,
      peak: peak,
      median: median,
      scale: scale,
      size: size,
    );
    for (final entry in labels) {
      final index = entry.index;
      final item = years[index];
      final lit = index == highlighted;
      final fontSize = entry.fontSize;
      if (room < fontSize) continue;
      final top = entry.bounds.top;
      final height = entry.bounds.height;
      final primaryStyle = style.copyWith(
        color: lit ? accent : foreground,
        fontSize: fontSize,
        fontWeight: FontWeight.w600,
        letterSpacing: -0.01 * fontSize,
        height: 1.0,
      );
      final secondaryStyle = style.copyWith(
        color: lit ? accent.withValues(alpha: .7) : muted,
        fontSize: fontSize,
        fontWeight: FontWeight.w500,
        letterSpacing: -0.01 * fontSize,
        height: 1.0,
      );
      final spacerStyle = primaryStyle.copyWith(
        fontSize: fontSize * .6,
        letterSpacing: 0,
      );
      final spans = <TextSpan>[];
      if (item.albums.isEmpty) {
        spans.add(TextSpan(text: '${item.plays}', style: primaryStyle));
      } else {
        for (var k = 0; k < item.albums.length; k++) {
          if (k > 0) {
            spans.add(TextSpan(text: '  ', style: spacerStyle));
          }
          spans.add(
            TextSpan(
              text: item.albums[k].name,
              style: k == 0 ? primaryStyle : secondaryStyle,
            ),
          );
        }
      }
      final painter = TextPainter(
        text: TextSpan(children: spans),
        textDirection: direction,
        ellipsis: '…',
        maxLines: 1,
      )..layout(maxWidth: room);
      painter.paint(canvas, Offset(left, top + (height - painter.height) / 2));
      painter.dispose();
    }
  }

  @override
  bool shouldRepaint(_ShelfPainter old) =>
      old.years != years ||
      old.median != median ||
      old.selected != selected ||
      old.cursor != cursor ||
      old.style != style ||
      old.scale != scale ||
      old.direction != direction ||
      old.foreground != foreground ||
      old.muted != muted ||
      old.accent != accent;
}
