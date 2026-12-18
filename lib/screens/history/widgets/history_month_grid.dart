part of 'history_charts.dart';

/// A month of local dates, Monday first. One tab stop per month. Up/down
/// advances a week, left/right one day. In compact overviews each month is
/// drawn by a single painter, keeping even a full year cheap to display.
class HistoryMonthGrid extends StatelessWidget {
  const HistoryMonthGrid({
    super.key,
    required this.days,
    this.month,
    this.selected,
    this.onSelected,
    this.focusNode,
    this.firstDay,
    this.lastDay,
    this.compact = false,
    this.showTitle = true,
    this.showReadout = false,
    this.maxGridHeight = double.infinity,
  });

  final List<HistoryCalendarDayCell> days;
  final DateTime? month;
  final String? selected;
  final ValueChanged<String>? onSelected;
  final FocusNode? focusNode;

  /// Optional inclusive day numbers for a partial month in the active scope.
  /// Out-of-range cells are absent from painting, gestures and semantics.
  final int? firstDay;
  final int? lastDay;
  final bool compact;
  final bool showTitle;

  /// Reserve a separate line for the inspected day in the expanded calendar.
  final bool showReadout;

  /// Optional constraint on the date cells, excluding the heading. Horizontal
  /// spacing remains unchanged in short panes.
  final double maxGridHeight;

  @override
  Widget build(BuildContext context) {
    final s = S.of(context);
    final origin = month ?? parseCalendarDateUtc(days.firstOrNull?.localDate);
    if (origin == null) return Text(s.historyNoDataForPeriod);
    final first = DateTime.utc(origin.year, origin.month);
    final length = DateTime.utc(origin.year, origin.month + 1, 0).day;
    final start = math.max(1, firstDay ?? 1);
    final end = math.min(length, lastDay ?? length);
    if (end < start) return const SizedBox.shrink();
    final offset = first.weekday - 1 + start - 1;
    final count = end - start + 1;
    final locale = verifiedHistoryDateLocale(context);
    final title = (compact ? DateFormat.MMM(locale) : DateFormat.yMMM(locale))
        .format(first);
    final full = DateFormat.yMMMEd(locale);
    final ink = _Ink(context);
    final values = {for (final d in days) d.localDate: d};
    DateTime date(int i) => DateTime.utc(first.year, first.month, i + start);
    String key(int i) => formatLocalDate(date(i));
    final cells = List.generate(count, (i) => values[key(i)]);
    String describe(int i) =>
        '${full.format(date(i))} · ${s.historyPlaysCount(cells[i]?.plays ?? 0)} · ${historySpokenDuration(context, cells[i]?.listenedMs ?? 0)}';
    final descriptions = showReadout ? List.generate(count, describe) : null;
    final selectedDate = parseCalendarDateUtc(selected);
    final current =
        selectedDate != null &&
            selectedDate.year == first.year &&
            selectedDate.month == first.month &&
            selectedDate.day >= start &&
            selectedDate.day <= end
        ? selectedDate.day - start
        : null;
    final initial =
        current ?? math.max(0, cells.indexWhere((d) => (d?.plays ?? 0) > 0));
    return LayoutBuilder(
      builder: (context, constraints) {
        // Band has room for six weeks of cells beside the full reading. A
        // narrow portrait layout keeps the value above its month instead.
        final width = constraints.maxWidth;
        final screenHeight = MediaQuery.sizeOf(context).height;
        const minCell = 13.0;
        final minReading = 96 * ink.scale;
        final strip =
            showReadout &&
            !showTitle &&
            screenHeight <= 180 &&
            screenHeight >= 6 * minCell + 4 &&
            width >= 7 * minCell + 8 + minReading;
        final pitch = strip
            ? math.min(
                (width - 8 - minReading) / 7,
                math.min((screenHeight - 4) / 6, 25.0),
              )
            : math.min(width / 7, compact ? 17.0 : 52.0);
        if (pitch <= 0) return const SizedBox.shrink();
        final readoutWidth = strip ? width - pitch * 7 - 8 : null;
        final weekdays =
            !compact &&
            !strip &&
            pitch > 25 * ink.scale &&
            maxGridHeight >= 7 * 21 * ink.scale;
        final rows = weekdays ? 7 : 6;
        final rowHeight = math.min(pitch, maxGridHeight / rows);
        if (rowHeight <= 0) return const SizedBox.shrink();
        final height = rowHeight * rows;
        final painter = _MonthPainter(
          ink,
          cells,
          start,
          offset,
          pitch,
          rowHeight,
          current,
          weekdays
              ? List.generate(
                  7,
                  (i) =>
                      DateFormat.E(locale).format(DateTime.utc(2024, 1, 1 + i)),
                )
              : const [],
        );
        void revealDay(int index) {
          // On a short display only a few weeks fit. Reveal the actual cell,
          // even in a nested or rotated scroll view, without taking focus.
          final box = context.findRenderObject();
          if (box is! RenderBox || !box.hasSize) return;
          final reduced =
              MediaQuery.disableAnimationsOf(context) ||
              MediaQuery.accessibleNavigationOf(context);
          box.showOnScreen(
            rect: painter
                .cellBounds(index)
                .shift(Offset(0, strip ? 0 : box.size.height - height)),
            duration: reduced
                ? Duration.zero
                : const Duration(milliseconds: 150),
            curve: Curves.easeOutQuint,
          );
        }

        return Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            if (showTitle) ...[
              Text(
                title,
                style: compact
                    ? ink.theme.typography.caption
                    : ink.theme.typography.bodyStrong,
                maxLines: 1,
                overflow: TextOverflow.ellipsis,
              ),
              const SizedBox(height: 4),
            ],
            SizedBox(
              width: strip ? width : pitch * 7,
              child: compact && onSelected == null
                  ? Semantics(
                      label: s.historyPlaysCount(
                        cells.fold<int>(0, (n, day) => n + (day?.plays ?? 0)),
                      ),
                      child: CustomPaint(
                        size: Size(pitch * 7, height),
                        painter: painter,
                      ),
                    )
                  : HistoryPlot(
                      label: title,
                      focusNode: focusNode,
                      count: count,
                      height: height,
                      readoutWidth: readoutWidth,
                      readoutHeight: descriptions == null
                          ? null
                          : _readoutHeight(
                              context,
                              descriptions,
                              readoutWidth ?? pitch * 7,
                            ),
                      initial: initial,
                      selected: current,
                      stride: 7,
                      onInspect: showReadout ? revealDay : null,
                      onSelected: onSelected == null
                          ? null
                          : (i) => onSelected!(key(i)),
                      describe: descriptions == null
                          ? describe
                          : descriptions.elementAt,
                      hitTest: (p, size) {
                        final row =
                            (p.dy / rowHeight).floor() - (weekdays ? 1 : 0);
                        final col = (p.dx / pitch).floor();
                        if (row < 0 || row > 5 || col < 0 || col > 6) {
                          return null;
                        }
                        final i = row * 7 + col - offset;
                        return i >= 0 && i < count ? i : null;
                      },
                      painter: (cursor) => cursor == null
                          ? painter
                          : _MonthPainter(
                              ink,
                              cells,
                              start,
                              offset,
                              pitch,
                              rowHeight,
                              cursor,
                              painter.weekdays,
                            ),
                    ),
            ),
          ],
        );
      },
    );
  }

  // A wrapped date must not move the cells under a held finger. Measure at
  // most one month when its data or constraints change, never while scrubbing.
  double _readoutHeight(
    BuildContext context,
    List<String> descriptions,
    double width,
  ) {
    var style = DefaultTextStyle.of(
      context,
    ).style.merge(FluentTheme.of(context).typography.caption);
    if (MediaQuery.boldTextOf(context)) {
      style = style.copyWith(fontWeight: FontWeight.bold);
    }
    final painter = TextPainter(
      textDirection: Directionality.of(context),
      textScaler: MediaQuery.textScalerOf(context),
      locale: Localizations.maybeLocaleOf(context),
    );
    var height = 0.0;
    for (final text in descriptions) {
      painter.text = TextSpan(text: text, style: style);
      painter.layout(maxWidth: width);
      height = math.max(height, painter.height);
    }
    painter.dispose();
    return height.ceilToDouble();
  }
}

class _MonthPainter extends CustomPainter {
  const _MonthPainter(
    this.ink,
    this.cells,
    this.start,
    this.offset,
    this.pitch,
    this.rowHeight,
    this.current,
    this.weekdays,
  );
  final _Ink ink;
  final List<HistoryCalendarDayCell?> cells;
  final int start;
  final int offset;
  final double pitch;
  final double rowHeight;
  final int? current;
  final List<String> weekdays;

  Rect cellBounds(int index) {
    final slot = offset + index;
    final row = slot ~/ 7 + (weekdays.isEmpty ? 0 : 1);
    return Rect.fromLTWH((slot % 7) * pitch, row * rowHeight, pitch, rowHeight);
  }

  @override
  void paint(Canvas canvas, Size size) {
    final brush = Paint();
    final padding = math.min(1.5, pitch * .09);
    final surface = Color.alphaBlend(
      ink.theme.scaffoldBackgroundColor,
      ink.theme.micaBackgroundColor,
    );
    final ramp = [
      Color.alphaBlend(ink.grid, surface),
      for (final strength in [.36, .56, .78, 1.0])
        Color.alphaBlend(ink.accent.withValues(alpha: strength), surface),
    ];
    for (var i = 0; i < weekdays.length; i++) {
      ink.label(
        canvas,
        weekdays[i],
        Offset((i + .5) * pitch, rowHeight / 2),
        pitch - 2,
        fontSize: 11,
      );
    }
    for (var i = 0; i < cells.length; i++) {
      final rect = cellBounds(i).deflate(padding);
      final cell = cells[i];
      final q = cell == null || cell.plays == 0 ? 0 : cell.quantile.clamp(1, 4);
      final fill = ramp[q];
      canvas.drawRect(
        rect,
        brush
          ..style = PaintingStyle.fill
          ..color = fill,
      );
      if (math.min(pitch, rowHeight) > 18 * ink.scale) {
        ink.label(
          canvas,
          '${i + start}',
          rect.center,
          pitch,
          color: q == 0 ? ink.secondary : historyOnColor(fill),
          fontSize: 11,
        );
      }
      if (i == current) {
        canvas.drawRect(
          rect,
          brush
            ..style = PaintingStyle.stroke
            ..strokeWidth = 2
            ..color = ink.foreground,
        );
      }
    }
  }

  @override
  bool shouldRepaint(_MonthPainter old) =>
      old.cells != cells ||
      old.current != current ||
      old.start != start ||
      old.ink != ink ||
      old.pitch != pitch ||
      old.rowHeight != rowHeight ||
      old.offset != offset;
}
