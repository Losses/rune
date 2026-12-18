import 'dart:math' as math;

import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter/services.dart';
import 'package:intl/intl.dart';

import '../../../utils/l10n.dart';
import '../widgets/history_metro.dart';
import '../widgets/history_raw_widgets.dart';

/// An adjustable weekday × hour heatmap with a single keyboard stop. Narrow
/// columns transpose the axes instead of shrinking the 24 hours to dots.
class HistoryWeekHeatmap extends StatefulWidget {
  const HistoryWeekHeatmap({
    super.key,
    required this.plays,
    required this.onOpenHour,
  });

  final List<int> plays;
  final ValueChanged<int> onOpenHour;

  @override
  State<HistoryWeekHeatmap> createState() => _HistoryWeekHeatmapState();
}

class _HistoryWeekHeatmapState extends State<HistoryWeekHeatmap> {
  int _slot = 0;
  int _peak = 0;
  bool _focused = false;
  final _node = FocusNode();

  @override
  void initState() {
    super.initState();
    _updatePeak();
    _slot = _peak;
  }

  @override
  void didUpdateWidget(HistoryWeekHeatmap oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (!identical(oldWidget.plays, widget.plays)) _updatePeak();
  }

  void _updatePeak() {
    _peak = 0;
    for (var i = 1; i < math.min(168, widget.plays.length); i++) {
      if (widget.plays[i] > widget.plays[_peak]) _peak = i;
    }
  }

  @override
  void dispose() {
    _node.dispose();
    super.dispose();
  }

  void _select(int index) {
    if (index == _slot || index < 0 || index >= 168) return;
    setState(() => _slot = index);
  }

  void _open() => widget.onOpenHour(_slot % 24);

  KeyEventResult _move(KeyEvent event, bool tall) {
    if (event is KeyUpEvent ||
        HardwareKeyboard.instance.isControlPressed ||
        HardwareKeyboard.instance.isAltPressed ||
        HardwareKeyboard.instance.isMetaPressed) {
      return KeyEventResult.ignored;
    }
    final key = event.logicalKey;
    if (key == LogicalKeyboardKey.enter ||
        key == LogicalKeyboardKey.numpadEnter ||
        key == LogicalKeyboardKey.space) {
      if (event is KeyDownEvent) _open();
      return KeyEventResult.handled;
    }
    final day = _slot ~/ 24;
    final hour = _slot % 24;
    final next = switch (key) {
      LogicalKeyboardKey.arrowLeft => tall
          ? (day > 0 ? _slot - 24 : _slot)
          : (hour > 0 ? _slot - 1 : _slot),
      LogicalKeyboardKey.arrowRight => tall
          ? (day < 6 ? _slot + 24 : _slot)
          : (hour < 23 ? _slot + 1 : _slot),
      LogicalKeyboardKey.arrowUp => tall
          ? (hour > 0 ? _slot - 1 : _slot)
          : (day > 0 ? _slot - 24 : _slot),
      LogicalKeyboardKey.arrowDown => tall
          ? (hour < 23 ? _slot + 1 : _slot)
          : (day < 6 ? _slot + 24 : _slot),
      LogicalKeyboardKey.home => 0,
      LogicalKeyboardKey.end => 167,
      _ => null,
    };
    if (next == null) return KeyEventResult.ignored;
    _select(next);
    return KeyEventResult.handled;
  }

  @override
  Widget build(BuildContext context) {
    final s = S.of(context);
    final m = HistoryMetro.of(context);
    final locale = verifiedHistoryDateLocale(context);
    final day = DateFormat.EEEE(locale);
    final abbreviation = DateFormat.E(locale);
    DateTime weekday(int index) => DateTime.utc(2024, 1, index + 1);
    String describe(int slot) {
      final count = widget.plays.elementAtOrNull(slot) ?? 0;
      return '${day.format(weekday(slot ~/ 24))} ${formatHourLabel(slot % 24)} · ${s.historyPlaysCount(count)}';
    }

    return LayoutBuilder(
      builder: (context, constraints) {
        final scale = MediaQuery.textScalerOf(context).scale(14) / 14;
        final tall = constraints.maxWidth < 320 * scale;
        final width = constraints.maxWidth;
        final rows = tall ? 24 : 7;
        final columns = tall ? 7 : 24;
        final pad = math.min(width * .24, (tall ? 26 : 40) * scale);
        final chartWidth = width - pad;
        final cellHeight = (chartWidth / columns).clamp(
          14.0,
          tall ? 16.0 : 24.0,
        );
        final chartHeight = rows * cellHeight;
        final labelHeight = 20 * scale;
        final accent = m.accent;
        final labelStyle = m.type(12, color: m.muted, tabular: true);

        void point(Offset local) {
          final column = (local.dx * columns / chartWidth).floor().clamp(
            0,
            columns - 1,
          );
          final row = (local.dy / cellHeight).floor().clamp(0, rows - 1);
          _select(tall ? column * 24 + row : row * 24 + column);
        }

        return Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            Semantics(
              container: true,
              slider: true,
              focusable: true,
              focused: _focused,
              label: s.historyThroughWeek,
              value: describe(_slot),
              hint: s.historyOpenClock,
              increasedValue: _slot < 167 ? describe(_slot + 1) : null,
              decreasedValue: _slot > 0 ? describe(_slot - 1) : null,
              onIncrease: _slot < 167 ? () => _select(_slot + 1) : null,
              onDecrease: _slot > 0 ? () => _select(_slot - 1) : null,
              onTap: _open,
              excludeSemantics: true,
              child: Focus(
                focusNode: _node,
                onFocusChange: (v) => setState(() => _focused = v),
                onKeyEvent: (_, event) => _move(event, tall),
                child: SizedBox(
                  height: chartHeight + labelHeight,
                  child: Stack(
                    children: [
                      for (var row = 0; row < rows; row += tall ? 4 : 1)
                        Positioned(
                          left: 0,
                          top: row * cellHeight,
                          width: math.max(0, pad - 4),
                          height: cellHeight,
                          child: FittedBox(
                            fit: BoxFit.scaleDown,
                            alignment: Alignment.centerLeft,
                            child: Text(
                              tall
                                  ? row.toString().padLeft(2, '0')
                                  : abbreviation.format(weekday(row)),
                              style: labelStyle,
                            ),
                          ),
                        ),
                      for (var col = 0; col < columns; col += tall ? 1 : 6)
                        Positioned(
                          top: chartHeight,
                          left: pad + col * chartWidth / columns,
                          width: chartWidth * (tall ? 1 : 6) / columns,
                          height: labelHeight,
                          child: FittedBox(
                            alignment: tall
                                ? Alignment.center
                                : Alignment.centerLeft,
                            fit: BoxFit.scaleDown,
                            child: Text(
                              tall
                                  ? abbreviation.format(weekday(col))
                                  : col.toString().padLeft(2, '0'),
                              style: labelStyle,
                            ),
                          ),
                        ),
                      Positioned(
                        left: pad,
                        top: 0,
                        width: chartWidth,
                        height: chartHeight,
                        child: MouseRegion(
                          onHover: (e) => point(e.localPosition),
                          cursor: SystemMouseCursors.precise,
                          child: GestureDetector(
                            behavior: HitTestBehavior.opaque,
                            onTapUp: (details) {
                              _node.requestFocus();
                              point(details.localPosition);
                            },
                            child: RepaintBoundary(
                              child: CustomPaint(
                                painter: _WeekPainter(
                                  cells: widget.plays,
                                  tall: tall,
                                  selected: _slot,
                                  peak:
                                      widget.plays.elementAtOrNull(_peak) ?? 0,
                                  accent: accent,
                                  base: m.tile,
                                  ink: m.ink,
                                  focused: _focused,
                                ),
                              ),
                            ),
                          ),
                        ),
                      ),
                    ],
                  ),
                ),
              ),
            ),
            HistoryAction(
              label: '${describe(_slot)} · ${s.historyOpenClock}',
              onPressed: _open,
              child: Padding(
                padding: const EdgeInsets.symmetric(vertical: 12),
                child: Text(
                  '${describe(_slot)}  ›',
                  style: m.type(12, color: m.secondary),
                ),
              ),
            ),
          ],
        );
      },
    );
  }
}

class _WeekPainter extends CustomPainter {
  const _WeekPainter({
    required this.cells,
    required this.tall,
    required this.selected,
    required this.peak,
    required this.accent,
    required this.base,
    required this.ink,
    required this.focused,
  });

  final List<int> cells;
  final bool tall;
  final bool focused;
  final int selected;
  final int peak;
  final Color accent;
  final Color base;
  final Color ink;

  @override
  void paint(Canvas canvas, Size size) {
    final width = size.width / (tall ? 7 : 24);
    final height = size.height / (tall ? 24 : 7);
    final paint = Paint();
    final colors = [
      base,
      for (var i = 1; i <= 4; i++) Color.lerp(base, accent, i / 4)!,
    ];
    for (var i = 0; i < 168; i++) {
      final count = cells.elementAtOrNull(i) ?? 0;
      final level = peak > 0 ? (count * 4 / peak).ceil().clamp(0, 4) : 0;
      final rect = Rect.fromLTWH(
        (tall ? i ~/ 24 : i % 24) * width,
        (tall ? i % 24 : i ~/ 24) * height,
        width,
        height,
      );
      canvas.drawRect(rect.deflate(1), paint..color = colors[level]);
      if (i == selected) {
        final outline = Paint()
          ..style = PaintingStyle.stroke
          ..strokeWidth = 2;
        canvas.drawRect(
          rect.deflate(1.5),
          outline..color = historyOnColor(colors[level]),
        );
      }
    }
    if (focused) {
      canvas.drawRect(
        (Offset.zero & size).deflate(1),
        Paint()
          ..style = PaintingStyle.stroke
          ..strokeWidth = 2
          ..color = ink,
      );
    }
  }

  @override
  bool shouldRepaint(_WeekPainter old) =>
      !identical(cells, old.cells) ||
      tall != old.tall ||
      selected != old.selected ||
      peak != old.peak ||
      focused != old.focused ||
      accent != old.accent ||
      base != old.base ||
      ink != old.ink;
}
