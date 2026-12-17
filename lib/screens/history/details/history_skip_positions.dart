import 'dart:math' as math;

import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter/foundation.dart' as foundation show listEquals;

import '../../../utils/l10n.dart';
import '../widgets/history_charts.dart';
import '../widgets/history_interaction.dart';
import '../widgets/history_metro.dart';
import 'history_detail_widgets.dart';

/// Combine the five-second source bins into the same five intervals used
/// by both the overview and the detailed habits report.
List<({String label, int count})> historySkipGroups(List<int> route) {
  // Each bin is five seconds. The last bin includes longer tracks.
  int count(int start, int end) =>
      route.skip(start).take(end - start).fold<int>(0, (total, n) => total + n);
  return [
    (label: '0:00–0:15', count: count(0, 3)),
    (label: '0:15–0:30', count: count(3, 6)),
    (label: '0:30–1:00', count: count(6, 12)),
    (label: '1:00–2:00', count: count(12, 24)),
    (label: '2:00+', count: count(24, math.max(24, route.length))),
  ];
}

const _binCount = 40;

/// Absolute-time callouts shared by the habits pane and the full report.
/// A skipped track still counts here if its duration was not recorded.
class HistorySkipCallouts extends StatelessWidget {
  const HistorySkipCallouts({
    super.key,
    required this.skipRoute,
    required this.skipped,
  });

  final List<int> skipRoute;
  final int skipped;

  @override
  Widget build(BuildContext context) {
    final groups = historySkipGroups(skipRoute);
    final peak = groups.reduce((a, b) => a.count >= b.count ? a : b);
    if (skipped == 0 || peak.count == 0) return const SizedBox.shrink();
    final early = groups.first.count + groups[1].count;
    final m = HistoryMetro.of(context);
    final s = S.of(context);

    Widget callout(String value, String label, String spoken, Color color) =>
        Semantics(
          excludeSemantics: true,
          label: '$spoken, $value',
          child: Column(
            mainAxisSize: MainAxisSize.min,
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              FittedBox(
                fit: BoxFit.scaleDown,
                alignment: AlignmentDirectional.centerStart,
                child: Text(
                  value,
                  style: m.type(
                    21,
                    weight: FontWeight.w300,
                    height: 1,
                    color: color,
                    tabular: true,
                  ),
                ),
              ),
              const SizedBox(height: 2),
              Text(label, style: m.type(11, color: m.muted)),
            ],
          ),
        );

    return Padding(
      padding: const EdgeInsets.only(top: 8, bottom: 20),
      child: Wrap(
        spacing: 28,
        runSpacing: 12,
        children: [
          callout(
            peak.label,
            s.historySkipTypical,
            s.historySkipWindow,
            m.accent,
          ),
          callout(
            detailPercent(100 * early / skipped),
            s.historySkipWithin,
            s.historySkipEarly,
            m.ink,
          ),
        ],
      ),
    );
  }
}

/// Skip positions as fractions of the track length. A known duration is
/// required to place a skip, so the absolute time histogram has a different
/// denominator and is used only by the two callouts above this chart.
class HistorySkipPositions extends StatelessWidget {
  const HistorySkipPositions({
    super.key,
    required this.skipBand,
    required this.skipped,
    this.height = 44,
    this.onOpen,
  });

  /// Forty consecutive intervals, each 2.5% of the song.
  final List<int> skipBand;

  /// Includes skipped tracks whose duration was not recorded.
  final int skipped;

  /// Height of the tiles alone, before the percentage scale.
  final double height;

  /// Open the habits report from the overview. On the report, taps inspect.
  final VoidCallback? onOpen;

  @override
  Widget build(BuildContext context) {
    final s = S.of(context);
    final m = HistoryMetro.of(context);
    if (skipped == 0) return Text(s.historyNoSkips);
    final known = skipBand.fold<int>(0, (n, v) => n + v);
    if (skipBand.length != _binCount || known <= 0) {
      final message = Text(
        s.historySkipBandUnavailable,
        style: m.type(14, color: m.secondary),
      );
      if (onOpen == null) return message;
      return HistoryAction(
        label: '${s.historyHabits}, ${s.historySkipBandUnavailable}',
        onPressed: onOpen!,
        child: Align(
          alignment: AlignmentDirectional.centerStart,
          child: message,
        ),
      );
    }

    final peak = skipBand.reduce(math.max);
    final palette = m.dark && !m.highContrast
        ? [
            const Color(0xff1a1d23),
            const Color(0xff2c313b),
            const Color(0xff4b5262),
            const Color(0xff8a92a2),
            m.accent,
          ]
        : [
            for (final alpha
                in m.highContrast
                    ? const [.12, .34, .58, .84]
                    : const [.08, .17, .32, .54])
              m.ink.withValues(alpha: alpha),
            m.accent,
          ];
    int level(int count) => switch (count / peak) {
      >= .75 => 4,
      >= .45 => 3,
      >= .15 => 2,
      > 0 => 1,
      _ => 0,
    };
    final colors = [for (final count in skipBand) palette[level(count)]];
    final scale = MediaQuery.textScalerOf(context).scale(12) / 12;
    final axisStyle = m.type(
      12 * scale,
      height: 1,
      color: m.muted,
      tabular: true,
    );
    String endpoint(int bin) =>
        bin.isEven ? '${bin * 5 ~/ 2}%' : '${bin * 5 ~/ 2}.5%';
    String describe(int index) {
      final count = skipBand[index];
      final range = s.historySkipBandRange(
        endpoint(index),
        endpoint(index + 1),
      );
      final share = s.historySkipBandShare(
        count,
        detailPercent(100 * count / known),
      );
      return '$range · $share';
    }

    // In the narrowest layout the page keeps a four-pixel margin. The
    // Cupertino track spans nine pixels and would intercept the last tiles.
    final compactIos =
        MediaQuery.sizeOf(context).width < 200 &&
        ScrollConfiguration.of(context).getPlatform(context) ==
            TargetPlatform.iOS;
    return Padding(
      padding: EdgeInsetsDirectional.only(bottom: 8, end: compactIos ? 6 : 0),
      child: Column(
        mainAxisSize: MainAxisSize.min,
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          LayoutBuilder(
            builder: (context, constraints) => HistoryPlot(
              label: s.historySkipBand,
              count: _binCount,
              initial: skipBand.indexOf(peak),
              height: height + 20 * scale,
              expandReadout: constraints.maxWidth < 420 * scale,
              describe: describe,
              onSelected: onOpen == null ? null : (_) => onOpen!(),
              hitTest: _SkipBandPainter.hit,
              painter: (cursor) => _SkipBandPainter(
                colors: colors,
                cursor: cursor,
                outline: m.ink,
                axisStyle: axisStyle,
                tileHeight: height,
              ),
            ),
          ),
          if (known < skipped)
            Padding(
              padding: const EdgeInsets.only(top: 6),
              child: Text(
                s.historySkipBandSample(known, skipped),
                style: m.type(12, color: m.muted),
              ),
            ),
        ],
      ),
    );
  }
}

class _SkipBandPainter extends CustomPainter {
  const _SkipBandPainter({
    required this.colors,
    required this.cursor,
    required this.outline,
    required this.axisStyle,
    required this.tileHeight,
  });

  final List<Color> colors;
  final int? cursor;
  final Color outline;
  final TextStyle axisStyle;
  final double tileHeight;

  // Keep all forty tiles visible on a watch. Let half of each gap belong
  // to the neighboring tile so scrubbing doesn't lose the readout.
  static double _gap(double width) => math.min(2, width / (_binCount * 3));

  static int? hit(Offset point, Size size) {
    if (size.isEmpty ||
        point.dx < 0 ||
        point.dx > size.width ||
        point.dy < 0 ||
        point.dy > size.height) {
      return null;
    }
    final gap = _gap(size.width);
    final pitch = (size.width + gap) / _binCount;
    return ((point.dx + gap / 2) / pitch).floor().clamp(0, _binCount - 1);
  }

  @override
  void paint(Canvas canvas, Size size) {
    if (size.isEmpty) return;
    final gap = _gap(size.width);
    final pitch = (size.width + gap) / _binCount;
    Rect tile(int i) => Rect.fromLTWH(i * pitch, 0, pitch - gap, tileHeight);
    final pen = Paint();
    for (final (i, color) in colors.indexed) {
      canvas.drawRect(tile(i), pen..color = color);
    }
    if (cursor case final index?) {
      final stroke = math.min(1.5, (pitch - gap) / 2);
      canvas.drawRect(
        tile(index).deflate(stroke / 2),
        pen
          ..color = outline
          ..strokeWidth = stroke
          ..style = PaintingStyle.stroke,
      );
    }

    final ticks = [
      for (final value in const [0, 25, 50, 75, 100])
        TextPainter(
          text: TextSpan(text: '$value%', style: axisStyle),
          textDirection: TextDirection.ltr,
          maxLines: 1,
        )..layout(),
    ];
    try {
      // Remove intermediate ticks before allowing a collision. Both ends
      // always remain present, even at the largest system text size.
      final edge = math.max(ticks.first.width, ticks.last.width);
      final room = edge + 4 + ticks[2].width / 2;
      final every = size.width >= 4 * room
          ? 1
          : size.width >= 2 * room
          ? 2
          : 4;
      final fit = math.min(
        1.0,
        size.width / (ticks.first.width + ticks.last.width + 4),
      );
      for (var i = 0; i <= 4; i += every) {
        final label = ticks[i];
        final x =
            size.width * i / 4 -
            label.width *
                fit *
                (i == 0
                    ? 0
                    : i == 4
                    ? 1
                    : .5);
        final y =
            tileHeight +
            (size.height - tileHeight) * .8 -
            label.computeDistanceToActualBaseline(TextBaseline.alphabetic) *
                fit;
        canvas.save();
        canvas.translate(x, y);
        canvas.scale(fit);
        label.paint(canvas, Offset.zero);
        canvas.restore();
      }
    } finally {
      for (final label in ticks) {
        label.dispose();
      }
    }
  }

  @override
  bool shouldRepaint(_SkipBandPainter old) =>
      old.cursor != cursor ||
      old.outline != outline ||
      old.axisStyle != axisStyle ||
      old.tileHeight != tileHeight ||
      !foundation.listEquals(old.colors, colors);
}
