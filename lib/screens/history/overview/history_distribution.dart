part of 'history_overview.dart';

/// A collaboration contributes one credit per artist. For discovery it is
/// still one play, even when several of its artists are new to the listener.
class _Distribution extends StatelessWidget {
  const _Distribution({
    required this.core,
    required this.previousPeriod,
    required this.period,
  });

  final HistoryOverviewCoreResponse core;
  final String? previousPeriod;
  final String period;

  @override
  Widget build(BuildContext context) {
    final m = HistoryMetro.of(context);
    final s = S.of(context);
    final foot = HistoryStageLayoutScope.of(context).chartHeight;
    final artists = core.topArtists;
    if (artists.isEmpty || core.spread.artistCredits <= 0) {
      return HistoryRawStateBanner(
        isEmpty: true,
        emptyMessage: s.historyNoArtistData,
      );
    }
    final five = artists.take(5).fold<int>(0, (n, t) => n + t.plays);
    final twenty = artists.take(20).fold<int>(0, (n, t) => n + t.plays);
    // If rankings and totals straddle an update, the observed credits are
    // still a lower bound for the chart and its spoken percentages.
    final total = math.max(core.spread.artistCredits, twenty);
    final values = [
      artists.first.plays,
      five - artists.first.plays,
      twenty - five,
      total - twenty,
    ];
    final headings = [
      s.historyRankLeader,
      s.historyRankNext,
      s.historyRankMiddle,
      s.historyRankTail,
    ];
    final colors = [
      m.accent,
      m.accent.withValues(alpha: .52),
      m.ink.withValues(alpha: .38),
      m.ink.withValues(alpha: .14),
    ];
    final previous = core.spread.prevTopFiveArtistsPct;
    final prior = previousPeriod;
    final share = core.spread.newArtistPlaysPct;
    final priorShare = core.spread.prevNewArtistPlaysPct;
    final topShare = 100 * five / total;
    return HistoryRawPane(
      spacing: 10,
      children: [
        DetailHeadline(
          value: detailPercent(topShare),
          label: s.historySpreadLabel,
          spokenValue: '${s.historyArtistCredits}, ${detailPercent(topShare)}',
        ),
        if (previous != null && prior != null)
          _ChangeLine.points(context, topShare, previous, prior),
        DetailClaim(
          topShare < 30
              ? s.historySpreadWide
              : topShare <= 50
              ? s.historySpreadBalanced
              : s.historySpreadNarrow,
        ),
        LayoutBuilder(
          builder: (context, bounds) {
            final scale = MediaQuery.textScalerOf(context).scale(12) / 12;
            final cell = foot > 250
                ? 15.0
                : foot > 200
                ? 12.0
                : 10.0;
            final side = math.min(cell * 10 + 27, bounds.maxWidth);
            final grid = Semantics(
              label: s.historyWaffleUnit,
              child: CustomPaint(
                size: Size.square(side),
                painter: _WafflePainter(total, values, colors),
              ),
            );
            final legend = Column(
              mainAxisSize: MainAxisSize.min,
              spacing: 8,
              children: [
                for (int i = 0; i < values.length; i++)
                  Semantics(
                    label: [
                      headings[i],
                      if (i == 0) artists.first.name,
                      _percent(values[i], total),
                    ].join(', '),
                    excludeSemantics: true,
                    child: Row(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      children: [
                        Padding(
                          padding: const EdgeInsets.only(top: 4),
                          child: ColoredBox(
                            color: colors[i],
                            child: const SizedBox.square(dimension: 10),
                          ),
                        ),
                        const SizedBox(width: 8),
                        Expanded(
                          child: Column(
                            crossAxisAlignment: CrossAxisAlignment.start,
                            mainAxisSize: MainAxisSize.min,
                            children: [
                              Text(
                                headings[i],
                                style: m.type(12, color: m.secondary),
                              ),
                              if (i == 0)
                                Text(
                                  artists.first.name,
                                  maxLines: 1,
                                  overflow: TextOverflow.ellipsis,
                                  style: m.type(12, color: m.muted),
                                ),
                            ],
                          ),
                        ),
                        const SizedBox(width: 8),
                        Text(
                          _percent(values[i], total),
                          style: m.type(
                            15,
                            weight: FontWeight.w600,
                            tabular: true,
                          ),
                        ),
                      ],
                    ),
                  ),
              ],
            );
            return bounds.maxWidth >= side + 20 + 158 * scale
                ? Row(
                    crossAxisAlignment: CrossAxisAlignment.end,
                    children: [
                      grid,
                      const SizedBox(width: 20),
                      Expanded(child: legend),
                    ],
                  )
                : Column(
                    mainAxisSize: MainAxisSize.min,
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: [grid, const SizedBox(height: 14), legend],
                  );
          },
        ),
        if (share != null) ...[
          const SizedBox.shrink(),
          _ShareRule(label: period, value: share),
          if (priorShare != null && prior != null && foot > 150)
            _ShareRule(label: prior, value: priorShare, muted: true),
        ],
      ],
    );
  }
}

class _WafflePainter extends CustomPainter {
  const _WafflePainter(this.total, this.parts, this.colors);
  final int total;
  final List<int> parts;
  final List<Color> colors;

  @override
  void paint(Canvas canvas, Size size) {
    final gap = math.min(size.shortestSide / 42, 3.0);
    final step = (size.shortestSide + gap) / 10;
    var index = 0;
    var accumulated = 0;
    final brush = Paint();
    for (var i = 0; i < parts.length; i++) {
      accumulated += parts[i];
      // Round the cumulative boundaries so the four shares total 100 cells.
      final end = (accumulated * 100 / total).round().clamp(0, 100);
      brush.color = colors[i];
      for (; index < end; index++) {
        canvas.drawRect(
          Rect.fromLTWH(
            index % 10 * step,
            index ~/ 10 * step,
            step - gap,
            step - gap,
          ),
          brush,
        );
      }
    }
  }

  @override
  bool shouldRepaint(_WafflePainter old) =>
      old.total != total ||
      !listEquals(old.parts, parts) ||
      !listEquals(old.colors, colors);
}

class _ShareRule extends StatelessWidget {
  const _ShareRule({
    required this.label,
    required this.value,
    this.muted = false,
  });
  final bool muted;
  final String label;
  final double value;

  @override
  Widget build(BuildContext context) {
    final s = S.of(context);
    final m = HistoryMetro.of(context);
    final fraction = (value / 100).clamp(0.0, 1.0);
    final left = '${s.historyNewBadge.toLowerCase()} ${detailPercent(value)}';
    final right =
        '${s.historyArtistsReturning.toLowerCase()} ${detailPercent(100 - value)}';
    final color = muted ? m.accent.withValues(alpha: .65) : m.accent;
    return Semantics(
      label: '$label, ${s.historyNewArtists} ${detailPercent(value)}, $right',
      hint: s.historyNewArtistDescription,
      excludeSemantics: true,
      child: ConstrainedBox(
        constraints: const BoxConstraints(maxWidth: 340),
        child: Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.start,
          spacing: 4,
          children: [
            _Legend(label),
            LayoutBuilder(
              builder: (context, bounds) {
                final filled = ((bounds.maxWidth - 2) * fraction).clamp(
                  0.0,
                  bounds.maxWidth,
                );
                return Row(
                  children: [
                    SizedBox(
                      height: 12,
                      width: filled,
                      child: ColoredBox(color: color),
                    ),
                    const SizedBox(width: 2),
                    Expanded(
                      child: SizedBox(
                        height: 12,
                        child: ColoredBox(color: m.bar),
                      ),
                    ),
                  ],
                );
              },
            ),
            Wrap(
              spacing: 12,
              children: [
                if (fraction > 0)
                  Text(
                    left,
                    style: m.type(
                      12,
                      color: muted ? m.muted : m.ink,
                      tabular: true,
                    ),
                  ),
                if (fraction < 1) _Legend(right),
              ],
            ),
          ],
        ),
      ),
    );
  }
}
